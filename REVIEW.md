<!-- reviewed-by: independent-subagent -->
<!-- rev: p8.41-ref-images rev1 -->
<!-- rev: p8.41-ref-images rev2 -->
<!-- rev: p8.42-video-compose-real-ffmpeg rev1 -->
<!-- rev: p8.43-video-compose-apad rev1 -->
<!-- rev: p8.44-video-compose-timeout rev1 -->
<!-- rev: p8.45-ui-smoke-temp-cleanup rev1 -->
<!-- rev: p8.46-round-table-guide rev1 -->
<!-- rev: p8.47-chat-window rev1 -->
<!-- rev: p8.47-chat-window rev2 -->
<!-- rev: p8.40-video-download-backoff rev2 -->
<!-- rev: p8.39-media-asset rev2 -->
<!-- rev: p8.34-menu-toggles -->
<!-- rev: p8.33-account-context-menu -->
<!-- rev: p8.32-sidebar-filter-reorder -->
<!-- rev: p8.31-account-settings-rev2 -->
<!-- rev: p8.31-account-settings -->
<!-- rev43: p8.26-chrome-error-reload -->
# 独立审议 (REVIEW)

## 审议结论
- 结论：**REVISIONS_REQUIRED**

理由：P6 的主体实现与自审数字都能对上（78 tests / 103 smoke / desktop 编译 全绿，E1/E2/E5 回退实验我能精确复现），`run_pool` 与 5 个纯求值器的行为与文档描述基本一致；但存在 1 个**阻断级**语义缺陷（部分失败的池子结果被当成成功写入缓存，失败 Bot 永久掉队且无法自愈）和 1 个**可达的卡死路径**（扇出一次性记账把默认 12 的派发预算顶爆，项目停在 Paused 且 `resume` 无效、UI 改不了 maxDispatches），两者自审文档都没写。

## 交付物清单
提交 `1c4a15f`（父 `0d7ce9d`）实际改动 9 个文件（`git show --stat 1c4a15f`）：

| 文件 | 改动 |
|---|---|
| `rust/crates/musedesk-runtime/src/executor.rs` | +636/-159：`run_pool`、`run_pure` 5 个求值器、`chat_request_for`、`finalize_reply`、`record_event_bot`、`candidate_texts`、`split_keywords`、`run_node` 三分支重构 |
| `rust/crates/musedesk-core/src/graph.rs` | +19：`GraphInput::Fanout` 变体 + reducer 分支；`check_terminal` 改 `Done \| Skipped` |
| `rust/crates/musedesk-core/src/catalog.rs` | `is_executable` 扩到 10 种；`bot_pool` label → 「Bot 池（扇出）」 |
| `rust/crates/musedesk-core/src/store.rs` | +21：`write_artifact_tagged` |
| `rust/crates/musedesk-core/tests/graph_flow.rs` | +2 tests；catalog 断言改为 10 可执行 / 4 惰性 |
| `rust/crates/musedesk-runtime/tests/p6_pool.rs` | 新增 520 行 / 6 tests |
| `rust/scripts/ui_smoke.mjs` | 假后端 CATALOG 同步 6 个 kind + label；2 条断言更新 |
| `VERIFICATION.md` / `rust/README.md` | P6 段文档 |

## 交叉审视发现

| # | 严重度 | 问题 | 建议 | 主代理是否已处理 |
|---|---|---|---|---|
| F1 | **阻断** | **部分失败的池子结果被写入缓存，失败 worker 永久掉队。** `executor.rs:279` 的 `self.cache.insert(cache_key, value.clone())` 对 `run_pool` 的 `Ok` 一视同仁，而 `run_pool` 只在 `ok == 0` 才 `Err`（`executor.rs:652`）。独立探针（临时测试，已删）：2 Bot，b2 超时 → pool `ok=1 failed=1`、`Done`、项目 `Completed`；随后加一个无关 sink 触发重跑（`update_project` 换图会重置 `state.json`，但 `cache.json` 保留）→ **runner 调用数 0**，pool 命中缓存仍 `ok=1`，merge 仍只有 `"甲"`。一次瞬时超时把该 Bot 从这个池节点的结果里永久剔除，除非改 config/inputs 让 `cache_key` 变化（改图/改节点标题都不行）。 | `failed > 0` 时不写缓存（只在 `failed == 0` 时 `cache.insert`）；或在输出里带 `partial: true` 并让 reducer 只重试失败 worker；至少不能把"降级结果"当"确定性结果"缓存。 | 否（自审未提） |
| F2 | **中（可达卡死）** | **扇出一次记 `N-1` 账，默认预算 12 会被池子顶爆，且 `resume` 救不回来、UI 改不了预算。** `executor.rs:638-648` 在池子跑完后一次性 `Fanout{extra: N-1}`；`graph.rs:439-450` 的预算闸在下一次 `enqueue_ready` 才触发，且 `resume` 会立刻再次撞闸。独立探针（临时测试，已删）：10 Bot 池 + `in→pool→merge→out`、默认 `max_dispatches=12`（`projects.rs:17`）→ 实测 `dispatches=12/12`、`merge=Done`、`out=Idle`、`paused=true`、`status=Paused`；再 `resume` → 仍 `Paused`，`project.budget_exhausted` 事件累计 2 条；把 `max_dispatches` 抬到 40 再 `resume` → `out=Done`、`Completed`。而 UI 的 `update_project` 只发 `{ graph, memberBotIds }`（`app.js:390-392`），`maxDispatches` 只在新建表单里能填（`index.html:101`）→ 真壳里这个项目**永久卡在 Paused**。 | ①`run_pool` 按剩余预算裁剪 worker 数（或超预算时提前 `Err` 走 `budget_exhausted` 而不是先派完再记账）；②`resume` 后不再立刻撞同一道闸（或允许一次越过）；③至少把这条写进「未验证/已知缺口」。 | 否（只写了"扇出计费只在池子跑完后一次性记账"，没写会卡死且不可恢复） |
| F3 | 中 | **池子 `ok=N failed=0`，merge 却报 `no usable candidates`。** `candidate_texts`（`executor.rs:887-925`）把 `text` 为空的候选静默丢弃；而 Bot 回复只有 `## ARTIFACT\n- status: DONE\n`（body 为空）时 `finalize_reply` 仍返回 `status: done`。探针：2 Bot 都只回 ARTIFACT 段 → pool `Done ok=2`，merge `Failed "merge_concat: no usable candidates"`，项目 `Failed`（还白重试 2 次）。错误信息把矛头指向 merge，误导排查。 | `run_pool` 把空 body 记成 `failed`（`"empty body"`），或在 merge 里区分"无候选"与"候选全为空"给明确错误。 | 否 |
| F4 | 低 | **`extra` 把没派发的 worker 也算成派发。** `executor.rs:638` 用 `bot_ids.len()`，但 unknown bot / disabled bot（`executor.rs:579-580`）根本没调 runner。探针：单个 disabled bot → `calls=0`，仍按 1 worker 记账；且 unknown/disabled 走"worker 失败"路径，触发 reducer 整体重试 2 次（白烧预算、报错文案是 `all 1 worker(s) failed`）。 | 只按真正派发的 worker 数计费；`botIds` 里出现 unknown/disabled 在循环前做配置校验并直接 `Err`（不重试）。 | 否 |
| F5 | 低 | **循环内 `record_event_bot(...)?` 会中途放弃，跳过 Fanout 记账。** `executor.rs:603`、`executor.rs:620`：第 k 个 worker 之后事件写失败 → `run_pool` 直接 `Err`，已派发 worker 的结果全丢、`Fanout` 少记 `N-1`，然后整个池子被重试。 | 事件写失败不该打断候选收集；至少在返回 `Err` 前补记 `Fanout`。 | 否 |
| F6 | 低 | **`config.botIds` 不是数组时静默回退到项目成员。** `executor.rs:547-558` 的 `and_then(Value::as_array)` 对字符串/对象都返回 `None` → 走 `member_bot_ids`。手写 `"botIds": "bot-1"` 会悄悄扇给全部成员。 | 类型不对就报错，不要和"空列表"共用回退。 | 否 |
| F7 | 低 | **`write_artifact_tagged` 只清洗 `tag`，不清洗 `task_id`；`tag` 清洗会撞名。** `store.rs:121-140`（与既有 `write_artifact` `store.rs:107-118` 同问题）：node id 来自前端 graph JSON，`graph::validate` 只查重不查字符集，含 `/` 或 `..` 的 node id 会让产物写到 `artifacts/` 之外；`tag` 清洗把 `a/b` 与 `a_b` 映射到同一文件名（bot id 当前是 `bot-xxx` 形态所以暂时撞不上）。 | 对 node id 做白名单校验（或两边都清洗）；`tag` 清洗后加短 hash 后缀防撞。 | 否（既有问题的延续） |
| F8 | 低（观察，既有） | **`node.dispatched` 事件实际记录在节点完成之后。** `chain` 深度优先（`executor.rs:331-360`，P6 之前就有）：`enqueue_ready` 先压 `RunNode` 再压 `EmitEvent(node.dispatched)`，前者递归跑完才轮到后者。探针事件序列：`... node.pool_worker ×3, node.completed, project.budget_exhausted, node.dispatched, node.dispatched`——池子让这个错位更刺眼（`node.pool_worker` 排在 `node.dispatched` 之前）。 | 把 `EmitEvent(node.dispatched)` 放在 `RunNode` 之前入队，或在 `run_node` 入口处记。 | 否（既有） |
| F9 | 低（文档） | `rust/README.md:252` 写节点输出为 `{ botId, name, status, done\|failed, contract, text \| error }`，与代码（`executor.rs:610-616`：`status` ∈ `"done"/"failed"`，`contract` = 契约状态串）对不上。 | 改成 `{ botId, name, status: "done"\|"failed", contract, text \| error }`。 | 否 |
| F10 | 低（观察，既有） | `role_salt` 只取 `(id, role_card, output_format)`（`projects.rs:26-33`），**不含 `private_memory`**；而 `chat_request_for` 把 `private_memory` 拼进 prompt（`executor.rs:743`）。改私有记忆不会改 `cache_key`/salt → 单聊和池子都会命中旧缓存。 | 把 `private_memory` 纳入 salt（或纳入 `cache_key`）。 | 否（既有） |
| F11 | 低 | `merge_judge` 是 `lower.contains(k)` 子串匹配（`executor.rs:443-447`）：`split_keywords` 切出单字符关键词（如 `a`、`/` 切完剩下的碎片）会命中几乎所有候选；`criteria` 端口接 Json 节点时 `value_to_text` 会把整个 JSON 当关键词串切。 | 关键词长度下限 2 + 词边界匹配；`criteria` 非字符串时报错或只取 `out` 字段。 | 部分（"关键词打分不是 LLM 评审"已写在缺口里，但子串/单字符问题没写） |

## 对自审(VERIFICATION.md)的复核

**「已验证」逐条核对（我自己跑的命令）**

- `cargo test --offline -p musedesk-core -p musedesk-runtime` → **EXIT=0**：`graph_flow 22 / p2_parity 23 / p3_flow 13 / p5_graph_edit 4 / p6_pool 6 / runtime_flow 10`，合计 78，与自审数字一致。**认可。**
- `node scripts/ui_smoke.mjs` → **EXIT=0，`103 passed, 0 failed, 103 total`**，与自审一致。**认可。**
- `cargo build -p musedesk-desktop` 我跑的是 `cargo check -p musedesk-desktop` → **EXIT=0**（1m46s，`Finished dev profile`）。编译结论成立，但我没跑完整 `build`/启动真壳，所以"壳能启动"这条**无法独立验证**（缺 GUI 环境）。**部分认可。**
- 对照实验：**E1 精确复现**（`graph.rs` `matches!(…Done|Skipped)` → `== Done` 后 `skipped_branch_sink_still_completes_the_project` 在 `graph_flow.rs:383` 挂，报错文案逐字一致）；**E2 精确复现**（`let extra = 0u32` 后 `p6_pool.rs:254` 挂，`left: 4`，对应 `right: 5`）；**E5 精确复现**（`if false && ok == 0` 后 `p6_pool.rs:326` 的 `calls().len()==4` 挂）。**E3 / E4 未复跑**（断言与代码路径都在，E4 的 `scored[i].2 > scored[best_idx].2` 方向我也读了，正确；但我没实测回退）。三次回退均已还原（`git checkout --`）。
- `run_pool` 行为逐条核对：顺序派发 ✓（for 循环，无并发）、去重且保持声明顺序 ✓（`retain` + `BTreeSet`，`executor.rs:568`）、空列表回退 `project.member_bot_ids` ✓（`executor.rs:562-567`）、产物 `artifacts/<pool>-<bot>-<attempt>.md` ✓、`node.pool_worker` 带 `bot_id` ✓、部分失败保留幸存者 ✓（当次运行）、全失败 `Err("bot_pool <id>: all N worker(s) failed: …")` ✓、`Fanout` 计 `workers-1` ✓。**认可（但见 F1/F4/F5 的遗漏）。**
- `run_pure` 五个求值器：空输入 → `Err("merge_*: no usable candidates")` ✓；`candidates` 非数组（字符串 / 单对象 / `{candidates:[…]}`）都有分支处理 ✓（探针实测：Transform 输出的裸字符串能当 1 个候选投票）；`merge_vote` 并列取先出现 ✓（严格 `>` 比较）；`merge_judge` 空 criteria → 关键词表为空、全 0 分 → 取第一条 ✓（与文档一致）；`branch_if` 的 `field`/`equals` 语义与文档一致 ✓（探针：非 JSON 输入 + `field:"verdict"` → 走 false 分支，`yes=Skipped`、`no=Done`、项目 `Completed`）；`transform` 非法 JSON 报错路径 ✓（探针：输入含 `"` → `Failed`，error=`transform: template is not valid JSON after substitution: …`）。**认可。**
- `graph.rs` 的 `check_terminal` 改 `Done | Skipped`：**安全性认可**。`any_active`（含 Queued/Running/WaitingHuman）→ `any_failed` → `any_idle` 三道闸都在 `all_sinks_done` 之前（`graph.rs:499-537`），所以：上游 Failed 导致 sink Skipped 时 `any_failed` 已拦住 → 走 `project.failed`（`p6_pool` 全失败用例实测 `merge/out=Skipped` 且 `project.status=Failed`，未被误判完成）；预算耗尽留下的 Idle 节点被 `any_idle` 拦住（探针 P1：`out=Idle` 时 `completed=false`）。`GraphInput::Fanout` 加变体对反序列化兼容 ✓：`#[serde(tag="kind", rename_all="snake_case")]` → `{"kind":"fanout",…}`，且 `GraphInput` 本身不落盘（只落 `GraphState`），旧 `state.json` 不受影响。**认可。**
- `run_node` 重构是否改变原有 `BotChat`/缓存命中/重试：对比 `git show 1c4a15f^` 的旧版，旧版是「纯节点分支」+「统一 runner 分支（`build_request` → `runner.run` → `finalize_output`）」，新版把 `finalize_output` 折进 `.and_then`、把 `BotChat` 的 prompt 组装抽到 `chat_request_for`，非 BotChat 的 `NodeRequest` 字段（`bot_id/account_id/prompt = None`）与旧版一致；缓存命中分支（`executor.rs:244-259`）和失败重试路径（reducer 未改）等价。**认可。**
- `store.rs` 的 `write_artifact_tagged`：`tag` 白名单 `[A-Za-z0-9_-]` ✓，但 `task_id` 不清洗（见 F7）。**部分认可。**

**「未验证 / 已知缺口」是否真实**

- 顺序扇出（非并行）——真实，`executor.rs:575` 是串行 `for`。
- 真壳里没实跑过多 Bot 图——真实。我补读 `bot_cmds.rs:299-315`：`WebviewRunner::run` 只要求 `prompt` + `account_id`，池子的 `chat_request_for` 两者都给且 `kind = BotChat`，结构上兼容，但确实没有端到端实跑，**这条缺口成立**。
- `merge_judge` 是关键词打分 / `merge_vote` 严格相等 / `branch_if` 只支持一层键 / `transform` 不做 JSON 转义——四条都与代码一致（转义那条我用探针实测报错复现）。
- 4 种 kind 仍不可执行、无硬闸——真实（`catalog.rs:32-46` + `bot_cmds.rs:306`）。
- 候选整体进 `state.json` / `cache.json`——真实。
- 扇出计费一次性记账——真实，但**低估了后果**（见 F2）。

**自审遗漏的关键风险**：F1（部分失败入缓存）、F2（超支卡死 + resume 无效 + UI 改不了预算）、F3（空 body 让 merge 失败）、F4（计费含未派发 worker）。另外 F7/F8/F10 是既有问题的延续，自审也没列。

## 独立意见

**不同意直接放行**，结论 **REVISIONS_REQUIRED**。

**交付前必须修复（阻断项）**
1. **F1**：`run_pool` 部分失败（`failed > 0`）的结果不得写入 `cache`（`executor.rs:279` 加条件即可），否则一次瞬时超时会让某个 Bot 在该池节点上永久缺席且无法通过重跑恢复。

**强烈建议同批修复（不阻断，但会影响真壳可用性）**
2. **F2**：扇出超预算导致项目永久 `Paused`（`resume` 无效、UI 无入口改 `maxDispatches`）。最小改法：`run_pool` 派发前按剩余预算裁剪 worker，或把 `Fanout` 超支时的 `budget_exhausted` 语义改成"允许本次 resume 越过"；退一步也要在 `VERIFICATION.md` 写明。
3. **F3**：`run_pool` 把空 body 的 worker 记成 `failed`，避免 `ok=N` 但 merge 报 `no usable candidates` 的误导。

**建议项（可延后）**
4. F4（计费只算真正派发的 worker、配置错误不重试）、F5（事件写失败不打断收集）、F6（`botIds` 类型错误报错）、F7（node id 白名单 / tag 防撞名）、F8（`node.dispatched` 事件顺序）、F9（README 输出形状笔误）、F10（`role_salt` 纳入 `private_memory`）、F11（`merge_judge` 单字符关键词 / Json criteria）。
5. 测试侧建议：给 F1（部分失败后重跑不得命中缓存）和 F2（超预算时的行为）各补一条断言，现有 6 条 `p6_pool` 测试没有覆盖这两条路径。

## § rev2 — 修复轮增量复审（PASS）

**结论：PASS。** F1–F11 逐条读代码核对 + 实跑测试 + 3 条 G 回退抽查（G1 / G2 / G8）均成立，未发现新的阻断/中等问题。工作区未提交改动（12 个文件 + 本次 `REVIEW.md`）保持原样，回退实验后已用备份精确还原（`sha256sum` 一致）。

### 逐条 F1–F11 核对

| # | 结论 | 证据（代码 + 测试） |
|---|---|---|
| F1（阻断） | **已修** | `executor.rs:286-288` `if cacheable(kind, &value) { self.cache.insert(...) }`；`cacheable`（`:934-939`）对 `NodeKind::BotPool` 检查 `value["failed"] as_u64 == 0`，`failed > 0` 不写缓存。新测试 `p6_pool::partial_pool_failure_is_not_cached_so_a_rerun_retries_every_worker` 走「b2 超时 → 改图重置 state 但保留 cache → 第二次两个 worker 都被重新派发 → `ok=2/failed=0` → 第三次命中缓存 0 次调用」，三段断言都在。G1 回退（`if true`）实测 FAILED：`p6_pool.rs:575 left: [] right: ["bot-3e8-0","bot-3e9-1"]`，与自审 G 表逐字一致。 |
| F2（中） | **已修** | `graph.rs:237-241` `budget_window`（`#[serde(default)]`，旧 state.json 反序列化为 0）；`GraphState::new` 置为 `max_dispatches`。`Resume`（`:589-615`）仅在 `dispatches >= max_dispatches` 时扩窗：`window = budget_window == 0 ? max_dispatches.max(1) : budget_window`，`max_dispatches = dispatches.saturating_add(window)`，发 `project.budget_extended`（text `max_dispatches <from> -> <to>`）；未达 cap 时不扩窗（`graph_flow` 测试末尾的 `wide` 用例覆盖）。扩窗后 `max_dispatches > dispatches`，`enqueue_ready` 的 `dispatches >= max_dispatches` 闸正常放行。`executor.rs:157-160` `load_state` 用 `project.max_dispatches.max(st.max_dispatches)` 且 `budget_window == 0` 时补 `project.max_dispatches`，扩过的上限重启不回缩。`DEFAULT_MAX_DISPATCHES` 12→24（`projects.rs:19`、`domain.rs:10`、`index.html:101`、`ui_smoke.mjs:251/388` 同步）。新测试 `p6_pool::pool_overrunning_the_budget_pauses_and_resume_grants_another_window` 断言暂停、`dispatches=5`、`merge=Idle`、resume 后 `max_dispatches=8`、`project.budget_extended` 文案 `3 -> 8`、重载后仍 8/3；`graph_flow::resume_after_budget_exhaustion_grants_another_window` 覆盖 1/1 窗口与「未达 cap 不扩窗」。G2 回退实测 FAILED：`graph_flow.rs:313 assertion failed: !st3.paused`，与 G 表一致。 |
| F3（中） | **已修（有残余，见下）** | `executor.rs:658-667`：`body.trim().is_empty()` 时回退 `value["raw"].trim()`（`finalize_reply` 输出含 `raw`，字段存在）。新测试 `p6_pool::pool_worker_with_empty_body_falls_back_to_the_raw_reply`：两个 bot 只回 `## ARTIFACT` → pool `ok=2 failed=0`、候选 `text` 含 `## ARTIFACT`、`merge=Done`、项目 Completed。G3 自审有对应回退断言（未复跑）。**残余**：`raw` 也为空时仍会产出 `status=done, text=""` 的空候选（`ok` 计入），merge 报 `no usable candidates (n received, all failed or empty)` —— 文案已准确但 pool 侧 `ok=N` 仍略误导；这条残余没写进 VERIFICATION/README（见建议 R1）。 |
| F4（低） | **已修** | `executor.rs:605-609` `planned = bot_ids.iter().filter(|bid| self.bots.iter().any(|b| b.id == **bid && b.enabled)).count()`，`extra = planned.saturating_sub(1)`；只按已知且启用的 worker 记账。测试 `p6_pool::pool_rejects_bad_bot_ids_and_charges_only_dispatched_workers` 的 (b)/(c) 断言 `dispatches == 4`（未知/禁用不额外计费）。残余：全 unknown/disabled 的池子仍走 `Err → NodeFailed → reducer 重试`（每次重试 1 dispatch），既有重试语义未变，低。 |
| F5（低） | **已修（结构性，无独立断言）** | `executor.rs:610-621` 的 `Fanout` reduce 位于 worker 循环（`:628`）之前，且直接写回 `self.state`；循环内 `record_event_bot(...)?` 失败时 `run_pool` 返回 `Err`，但 `self.state` 已含 `Fanout` 记账，`run_node` 再基于它 reduce `NodeFailed`，记账不会跳过。VERIFICATION 诚实写明「无法注入 IO 故障，无独立断言」，可接受。 |
| F6（低） | **已修** | `executor.rs:569-590` 严格 match：`None/Null → 空（回退成员）`；`Array` 元素非字符串 → `Err("bot_pool <id>: config.botIds must contain only bot id strings, got …")`；字符串/对象/其它 → `Err("… must be an array of bot ids, got …")`。测试 (a) 断言字符串 `botIds` 时 `runner.calls().is_empty()`、`pool=Failed`、错误含 `must be an array of bot ids`。G4a 自审有对应回退断言（未复跑）。 |
| F7（低） | **已修（撞名残余已记录）** | `store.rs:160-170` `safe_component`（unicode 字母数字 + `-`/`_` 保留，其余含 `/ \ . : 空格` → `_`，空 → `_`）；`write_artifact`（`:114`）与 `write_artifact_tagged`（`:131-135`）的 `task_id`、`tag` 都过它。`graph_flow::store_roundtrip` 追加 `../../evil`、`../../a/b`、空串断言父目录仍是 `artifacts/`。tag 撞名残余 VERIFICATION 已如实列出。 |
| F8（低） | **已修** | `graph.rs:483-496` `EmitEvent(node.dispatched)` 在 `RunNode` 之前 `push`，`chain` 先进先出 → 事件序 `dispatched → pool_worker/artifact → completed`。`p3_flow::executor_runs_single_bot_project_end_to_end` 对 `in/bot/out` 断言 `pos(dispatched) < pos(completed)`。G8 回退实测 FAILED：`p3_flow.rs:415 in: node.dispatched must precede node.completed`，与 G 表一致。 |
| F9（低/文档） | **已修** | `rust/README.md` 输出形状改为 `status: "done"\|"failed", contract`，并补了 `contract` 语义说明。 |
| F10（低） | **已修** | `projects.rs:28-42` `role_salt` 条目改为 4 元组 `(id, role_card, output_format, private_memory)`；`p3_flow::role_salt_tracks_role_cards` 追加改 `private_memory` 后 `salt2 != salt3` 断言。旧 state.json 因 salt 不匹配被 `load_state` 拒绝 → 用 `GraphState::new` 重建（见建议 R4：升级一次性重置在途项目状态，属预期失效语义）。G6 自审有对应回退断言（未复跑）。 |
| F11（低） | **已修（有文档小瑕疵，见 R2）** | `executor.rs:1011` `k.chars().count() >= 2` 丢弃单字符关键词；新测试 `p6_pool::judge_ignores_single_character_keywords` 断言 `keywords == ["性能"]`、`out == "这套方案性能很好"`、`score == 1`（`"a"` 不再命中 `banana`）。`merge_judge` 的 `criteria` 分支（`:447-460`）：非空字符串直接用；对象取 `out` 或 `text`；其它/空回退 `config.criteria`。逻辑合理，但对象缺 `out`/`text` 时得空串而非回退 `config.criteria`，README「otherwise config.criteria」表述略宽（见 R2）。G7 自审有对应回退断言（未复跑）。 |

### 实际跑过的命令与结果

```
cd "E:/第二电脑/Muse desk/muse-desk/rust"
cargo test --offline -p musedesk-core -p musedesk-runtime \
  --config 'source.tuna.registry="sparse+https://mirrors.tuna.tsinghua.edu.cn/crates.io-index/"'
→ EXIT=0
  graph_flow 23 / p2_parity 23 / p3_flow 13 / p5_graph_edit 4 / p6_pool 11 / runtime_flow 10
  合计 84 passed, 0 failed（与 VERIFICATION 完全一致）

node scripts/ui_smoke.mjs
→ EXIT=0  "103 passed, 0 failed, 103 total"（一致）
```

G 抽查（备份 → 单点回退 → 跑对应测试 → `cp` 还原 → `sha256sum` 核对一致 → 全量重跑）：

| 实验 | 回退点 | 实测 |
|---|---|---|
| G1（F1） | `executor.rs` `if cacheable(kind, &value)` → `if true` | FAILED `p6_pool.rs:575`，`left: [] right: ["bot-3e8-0","bot-3e9-1"]`，文案与 G 表一致；已还原 |
| G2（F2） | `graph.rs` Resume 分支 `if st.dispatches >= st.max_dispatches` → `if false && …` | FAILED `graph_flow.rs:313 assertion failed: !st3.paused`，与 G 表一致；已还原 |
| G8（F8） | `graph.rs` `enqueue_ready` 里 EmitEvent/RunNode 两块交换顺序 | FAILED `p3_flow.rs:415 in: node.dispatched must precede node.completed`，与 G 表一致；已还原 |

还原后核对 `sha256sum`：`executor.rs = 6d6f9004…`、`graph.rs = 6b2133fc…` 与实验前一致；随后重跑全量 `cargo test` → EXIT=0，仍是 84 绿（23/23/13/4/11/10）。未创建任何临时探针文件，`git status --short` 仅剩原有 12 个未提交改动 + `REVIEW.md`。

### 残余风险 / 建议（均非阻断）

- **R1（F3 残余）**：`raw` 也为空时（bot 返回空串）pool 仍记 `ok=N`、候选 `text=""`，下游 merge 报 `no usable candidates (N received, all failed or empty)`。建议后续把「空 body 且空 raw」记为 worker 失败，或在 README/VERIFICATION 明写这条残余。
- **R2（F11 文档小瑕疵）**：`criteria` 端口是对象但无 `out`/`text` 时得到空关键词，不回退 `config.criteria`；README 的「otherwise `config.criteria`」建议改成「非字符串/空字符串/对象缺字段时的实际行为」，或补上缺字段回退。
- **R3（F4 残余）**：全部 unknown/disabled 的池子仍按 `Err` 走 reducer 重试（`max_attempts=2`，每次重试计 1 dispatch）；低，属既有重试语义。
- **R4（F10 升级副作用）**：`role_salt` 变为 4 元组后，升级前保存的 `state.json` 会因 salt 不匹配被丢弃并重建（在途项目回到 Idle、dispatches 清零），旧 `cache.json` 条目也因 cache_key 变化不可达；这是预期失效语义，但建议在 P6 发布说明里提一句。
- **R5（F2 边缘）**：`load_state` 的 `max(project, state)` 意味着把 `project.max_dispatches` 调小不会缩小已有 state 的上限（直到改图重置 state），且 `budget_window` 在项目预算变更后不跟着更新；另外 `u32::MAX` 时 `saturating_add` 会让 `max == dispatches`（理论边缘，实际不可达）。
- **R6（F5 残余，已记录）**：循环中途事件写失败仍会整池 `Err` 并重试（只是不再漏记账），且无独立断言；VERIFICATION 已如实说明。
- **R7（F7 残余，已记录）**：`safe_component` 会把 `a/b` 与 `a_b` 映射到同一文件名，tag 撞名未加短 hash；VERIFICATION 已如实说明。
- **测试侧**：F5 无鉴别断言、merge 错误文案无断言、`merge_judge` 的 criteria 对象分支无测试，VERIFICATION 已列出；可在 P7 顺手补。

## § rev3 — R1 修复增量复审（PASS）

**结论：PASS。** R1 已修，实现与 README / VERIFICATION 描述一致；未发现新的阻断/中等问题。工作区 4 个未提交改动（`executor.rs` / `p6_pool.rs` / `rust/README.md` / `VERIFICATION.md`）保持原样，本次只改了 `REVIEW.md`（首行标记 + 本段）。H1 回退实验用 `/tmp` 备份还原，`sha256sum` 核对一致。

### R1 核对（代码 + 测试）

| 检查点 | 结论 | 证据 |
|---|---|---|
| 空回复判定 `text.trim().is_empty()` 覆盖范围 | **通过** | `executor.rs:657-666` 先按 F3 算 `text`（`body.trim()` 为空 → `raw.trim()`，否则 `body`），`:667` 判 `text.trim().is_empty()`。逐例核对：`NodeOutput::reply("")` → `contract.rs:28-44` 得 `body=""`、`raw=""` → `text=""` → **failed**；纯空白 `"  \n "` → `body` 经 `trim` 为 `""`、`raw.trim()` 为 `""` → **failed**；只有 `## ARTIFACT` 段（F3）→ `body=""`、`raw` 非空 → `text` 含 `## ARTIFACT` → **done**；body 非空但 `raw` 为空（如预解析 contract 的 `body="hi", raw=""`）→ `body.trim()` 非空 → `text=body` → **done**。 |
| `ok`/`failed`/`errors`、事件文案、候选形状 | **通过** | `executor.rs:667-686`：`failed += 1`、`errors.push("{bid}: empty reply")`、`node.pool_worker` text `failed: empty reply`、候选 `{botId, name, status:"failed", error:"empty reply", text:""}`（与 `Err` 分支 `:704-720` 同形，不含 `contract`）；`else` 分支 `:687-702` 才 `ok += 1` + `done (status=…, N chars)` + `{botId, name, status:"done", contract, text}`。与 `rust/README.md:255-266` 输出形状和「空/纯空白 → failed `empty reply`」描述逐字一致；与 `VERIFICATION.md` R1 段一致。 |
| 全空回复路径 | **通过** | `ok == 0` → `executor.rs:724-729` `Err("bot_pool <id>: all N worker(s) failed: …: empty reply")` → reducer 重试；测试 `p6_pool.rs:851-873` 断言 `pool=Failed`、error 含 `all 2 worker(s) failed` 与 `empty reply`、`runner.calls().len()==4`（2 bot × 2 attempt）、`state.failed`。 |
| 部分空回复路径 | **通过** | 测试 `p6_pool.rs:833-849`：b1 回 `""`、b2 回正常回复 → `ok=1 failed=1`、`out[0]={status:"failed", error:"empty reply", text:""}`、存在 `node.pool_worker` text `failed: empty reply` 事件、`merge.out == "乙的方案"`（`candidate_texts` `:999-1002` 跳过 `status=failed`）、项目 `Completed`。 |
| 空回复池不入缓存 | **通过** | `cacheable`（`executor.rs:956-961`）在 `kind == BotPool` 时要求 `failed == 0`；空回复池 `failed >= 1` → 不写 `cache`，重跑会重派。 |
| F3 原测试仍绿 | **通过** | `p6_pool::pool_worker_with_empty_body_falls_back_to_the_raw_reply`（`p6_pool.rs:669-704`）在 12 tests 全绿中通过；只有 `## ARTIFACT` 段仍判 `done`。 |

### 实际跑过的命令与结果

```
cd "E:/第二电脑/Muse desk/muse-desk/rust"
cargo test --offline -p musedesk-core -p musedesk-runtime \
  --config 'source.tuna.registry="sparse+https://mirrors.tuna.tsinghua.edu.cn/crates.io-index/"'
→ EXIT=0
  graph_flow 23 / p2_parity 23 / p3_flow 13 / p5_graph_edit 4 / p6_pool 12 / runtime_flow 10
  合计 85 passed, 0 failed（与 VERIFICATION 一致，p6_pool 11 → 12）

node scripts/ui_smoke.mjs
→ EXIT=0  "103 passed, 0 failed, 103 total"（一致）
```

H1 回退实验（`cp executor.rs /tmp/executor.rs.rev3.bak` → 改 `:667` `if text.trim().is_empty() {` → `if false && text.trim().is_empty() {` → 跑单测 → `cp` 还原 → `sha256sum` 核对 → 全量重跑）：

```
cargo test --offline -p musedesk-runtime --test p6_pool \
  --config 'source.tuna.registry="sparse+https://mirrors.tuna.tsinghua.edu.cn/crates.io-index/"' \
  pool_worker_with_an_empty_reply
→ EXIT=101  FAILED
  test pool_worker_with_an_empty_reply_is_a_failed_candidate ... FAILED
  panicked at crates\musedesk-runtime\tests\p6_pool.rs:837:5:
    left: Number(2)
   right: 1
```

与 VERIFICATION 的 H1 表逐字一致（`left: Number(2) right: 1`，`ok` 变回 2）。还原后 `executor.rs` sha256 = `437787fe7b81d2c3f461db77bd12e98238c989a05eeaaeae11694d114d1b0c67`，与实验前备份一致（`diff -q` 无差异），`:667` 已恢复 `if text.trim().is_empty() {`；全量重跑 `cargo test` → EXIT=0，仍 85 绿（23/23/13/4/12/10）。`git status --short` 仅原有 4 个未提交改动 + `REVIEW.md`。

### 残余风险 / 建议（均非阻断）

- **R1 已关闭**：原 R1（空回复记 `ok=N` + `text:""`）已修复并有测试 + H1 回退断言管住。
- **R2（F11 文档小瑕疵）**：仍在，未动（`merge_judge` 的 `criteria` 对象缺 `out`/`text` 时得空关键词、不回退 `config.criteria`；README 表述仍略宽）。
- **R3（F4 残余）**：仍在，未动（全 unknown/disabled 的池子仍按 `Err` 走 reducer 重试）。
- **R4（F10 升级副作用）**：仍在，未动（`role_salt` 4 元组导致旧 `state.json`/`cache.json` 一次性失效）。
- **R5（F2 边缘）**：仍在，未动（`load_state` 的 `max(project, state)` 不缩小上限）。
- **R6（F5 残余）**：仍在，未动（循环内事件写失败仍整池 `Err` 重试，无独立断言）。
- **R7（F7 残余）**：仍在，未动（`safe_component` 撞名未加短 hash）。
- **R8（新观察，极低）**：空回复池现在进入全失败重试路径，每次重试都会再次 `Fanout` 记账 `planned-1` 并重派全部 worker（2 bot × 2 attempt 时多计 1 dispatch）；这是既有全失败池的重试语义（见 R3），非 R1 引入的新缺陷，但意味着一个持续返回空串的 Bot 会按 `max_attempts` 消耗派发预算。若后续想收紧，可在重试前对"配置/空回复类确定性失败"不做整池重试，或按剩余预算裁剪 worker。
- **测试侧**：新测试 (b) 未断言空回复候选不入 `cache.json`（依赖 F1 的 `cacheable` 既有测试覆盖），也未断言 `node.pool_worker` 事件在 (b) 中的条数；非阻断，可在 P7 顺手补。


## § rev4 — R2 修复增量复审（PASS）

**结论：PASS。** R2 已修，实现与 README / VERIFICATION 描述一致；未发现新的阻断/中等问题。工作区 4 个未提交改动（`executor.rs` / `p6_pool.rs` / `rust/README.md` / `VERIFICATION.md`）保持原样，本次只改了 `REVIEW.md`（首行标记 + 本段）。H2 回退实验用 `/tmp` 备份还原，`sha256sum` 核对一致。

### R2 核对（代码 + 测试）

| 检查点 | 结论 | 证据 |
|---|---|---|
| `from_port` 分支覆盖 | **通过** | `executor.rs:447-465`。逐例：① 非空字符串 → `:451` `Some(s.clone())`；② 纯空白字符串 → guard `!s.trim().is_empty()` 不成立，不命中 Object 分支，落 `_ => None`（`:457`）→ 回退 `config.criteria`（`:459-465`）；③ 对象 `out` 非空 → `:452-456` `o.get("out")` → `value_to_text` → `filter(!trim().is_empty())` → `Some`；④ 对象只有 `text` → `o.get("out")` 为 `None` → `or_else(|| o.get("text"))` → `Some`；⑤ 对象两者都缺或为空串/空白 → `None` → 回退 config；⑥ `null` / 数字 / 布尔 → 既非 String 也非 Object → `_ => None` → 回退 config；⑦ 端口未接（`inputs.get("criteria")` 为 `None`）→ `_ => None` → 回退 config。 |
| `value_to_text` 对非字符串字段 | **通过（已如实记录）** | `executor.rs:951-957`：`Null → ""`，其它非字符串走 `other.to_string()` → `{"out":42}` 得 `"42"`，再经 `split_keywords`（`:1031-1043`，长度 ≥2 保留）得关键词 `["42"]`，不是错误；与 `branch_if`（`:504`、`:513`）及 `candidate_texts`（`:1011`）的既有 `value_to_text` 用法一致。`VERIFICATION.md:482` 已如实写明「未专门测」。**合理。** |
| 新测试图合法性（validate） | **通过** | 端口表 `domain.rs:175/178/179`：`MergeJudge` `criteria: Text`、`HumanGate` `in: Any / out: Any`、`Transform` `in: Text / out: Json`。`graph.rs:114-120` 允许 `from_ty != to_ty` 时任一端为 `Any`：`xform.out(Json) → gate.in(Any)` ✓、`gate.out(Any) → merge.criteria(Text)` ✓；`Transform.out` 的 Json 不能直连 Text，经 `HumanGate` 的 `Any` 中转是唯一合法路径，与 `p6_pool.rs:887-888` 注释和 VERIFICATION 描述一致。`update_project`（`projects.rs:206`）调用 `validate`，`set_graph`（`p6_pool.rs:152-160`）`unwrap` 通过 → 图合法。 |
| gate 确实挡住 merge、approve 后走完 | **通过** | `resolve_inputs`（`graph.rs:390-408`）对上游 `WaitingHuman` 返回 `Blocked`；`p6_pool.rs:919-920` 断言 `gate = WaitingHuman`、`merge = Idle`。`human_decision("gate", true, …)` 走 `graph.rs:714-753`：gate → `Done`，`output = {"out": inputs["in"]}`（即 `xform` 的模板对象，经 `extract_port` `graph.rs:377-388` 取出 `out` 端口值），随后 `enqueue_ready` 放行 merge；`p6_pool.rs:921-922` 断言 `completed`。 |
| (a) 真的命中回退 config | **通过** | `p6_pool.rs:905` 模板 `{"verdict":"x"}` → criteria 端口值 `{"verdict":"x"}`（无 `out`/`text`）→ 回退 config `"性能,安全"` → `keywords == ["性能","安全"]`；b1「这套方案只谈性能」命中 1，b2 0 分 → `out == "这套方案只谈性能"`、`score == 1`（`:924-930`）。 |
| (b) 真的命中端口文本、任务文本不同 | **通过** | `p6_pool.rs:933` 模板 `{"out":"安全"}` → criteria 端口对象 `out = "安全"` → `keywords == ["安全"]`（若仍用 config 会是 `["性能","安全"]`，断言能区分）；b2「这套方案谈安全」1 分、b1 0 分 → `out == "这套方案谈安全"`、`score == 1`（`:950-952`）。任务文本 (a)「评审：挑一份方案」vs (b)「评审：再挑一份方案」**不同**；`cache_key`（`graph.rs:357-361`）对 node+inputs+role_salt 哈希，InputText 输出不同 → pool/merge 均不命中 (a) 的缓存。 |
| 原有 judge / vote 测试仍绿 | **通过** | `pool_vote_picks_the_majority_and_judge_picks_by_criteria`（`p6_pool.rs:339`）、`judge_ignores_single_character_keywords`（`:783`）在 p6_pool 13 passed 中通过。 |
| 文档与实现一致 | **通过** | `rust/README.md:37` 与 `:314` 均为 `13`；`:294-296` criteria 语义（非空字符串直接用；对象取 `out`/`text`，缺失或空、未接/其它类型回退 `config.criteria`）与 `executor.rs:450-465` 一致；`VERIFICATION.md:444-484` 的交付物 / 实测 / H2 表 / 缺口均与实测一致；总数 86 = 23+23+13+4+13+10。 |

### 实际跑过的命令与结果

```
cd "E:/第二电脑/Muse desk/muse-desk/rust"
cargo test --offline -p musedesk-core -p musedesk-runtime \
  --config 'source.tuna.registry="sparse+https://mirrors.tuna.tsinghua.edu.cn/crates.io-index/"'
→ EXIT=0
  graph_flow 23 / p2_parity 23 / p3_flow 13 / p5_graph_edit 4 / p6_pool 13 / runtime_flow 10
  合计 86 passed, 0 failed（与 VERIFICATION 一致，p6_pool 12 → 13）

node scripts/ui_smoke.mjs
→ EXIT=0  "103 passed, 0 failed, 103 total"（一致）

cargo check -p musedesk-desktop --offline --config 'source.tuna.registry="sparse+…"'
→ EXIT=0  Finished `dev` profile in 18.42s（未跑完整 build / 启动真壳）
```

H2 回退实验（`cp executor.rs /tmp/executor.rs.rev4.bak` → 把 `executor.rs:450-465` 的 `from_port` 改回旧写法（对象 `o.get("out").or_else(|| o.get("text")).map(value_to_text).unwrap_or_default()`，不回退 config）→ 跑单测 → `cp` 还原 → `sha256sum` 核对 → 全量重跑）：

```
cargo test --offline -p musedesk-runtime --test p6_pool \
  --config 'source.tuna.registry="sparse+https://mirrors.tuna.tsinghua.edu.cn/crates.io-index/"' \
  judge_uses_config_criteria
→ EXIT=101  FAILED
  test judge_uses_config_criteria_when_the_port_object_has_no_text ... FAILED
  panicked at crates\musedesk-runtime\tests\p6_pool.rs:924:5:
  assertion `left == right` failed: falls back to config.criteria:
    {"keywords":[],"out":"这套方案只谈性能","score":0,"scores":[{"botId":"bot-3e8-0","score":0},{"botId":"bot-3e9-1","score":0}]}
    left: Array []
   right: Array [String("性能"), String("安全")]
```

与 `VERIFICATION.md:477` 的 H2 表逐字一致。还原后 `executor.rs` sha256 = `4cef14c899212fd0f4f6c8d4e1c384157f3af793aa3ced3f03ada868bc886ba2`，与备份一致（`diff -q` 无差异）；全量重跑 `cargo test` → EXIT=0，仍 86 绿（23/23/13/4/13/10）。`git status --short` 仅原有 4 个未提交改动 + 本次 `REVIEW.md`。

### 残余风险 / 建议（均非阻断）

- **R2 已关闭**：`merge_judge` 的 `criteria` 端口对象缺 `out`/`text` 时回退 `config.criteria`，有新测试 + H2 回退断言管住，README 表述已同步。
- **R3（F4 残余）**：仍在，未动（全 unknown/disabled 的池子仍按 `Err` 走 reducer 重试，每次重试计 1 dispatch）。
- **R4（F10 升级副作用）**：仍在，未动（`role_salt` 4 元组导致旧 `state.json`/`cache.json` 一次性失效）。
- **R5（F2 边缘）**：仍在，未动（`load_state` 的 `max(project, state)` 不缩小上限）。
- **R6（F5 残余）**：仍在，未动（循环内事件写失败仍整池 `Err` 重试，无独立断言）。
- **R7（F7 残余）**：仍在，未动（`safe_component` 撞名未加短 hash）。
- **R8（全失败重试记账）**：仍在，未动（全失败重试每次再记 `Fanout` `planned-1`）。
- **R9（新观察，极低）**：`executor.rs:452-456` 的 `o.get("out").or_else(|| o.get("text"))` 在「`out` 存在但为 `null`/空串、`text` 非空」时不回落 `text`，直接回退 `config.criteria`（如 `{"out":null,"text":"安全"}` → 用 config 而非 `"安全"`）。与 `README.md:294-296`「缺失或空 → `config.criteria`」的表述不矛盾，但若想更贴合「取 `out` 或 `text`」，可先对 `out` 做非空过滤再 `or_else(text)`。
- **测试侧（非阻断）**：新测试 (b) 未像 (a) 那样断言 approve 前 `gate = WaitingHuman` / `merge = Idle`；未专门覆盖空白字符串 / `null` / 数字 / 布尔 criteria 与 `{"out":42}`（实现读代码正确，`VERIFICATION.md:482` 已如实列出 `{"out":42}` 未测）。可在 P7 顺手补。

## § rev5 — R7 修复增量复审（PASS）

**结论：PASS。** R7（`safe_component` 撞名）已修，实现与 README / VERIFICATION 描述一致；未发现新的阻断/中等问题。工作区 4 个未提交改动（`store.rs` / `graph_flow.rs` / `rust/README.md` / `VERIFICATION.md`）保持原样，本次只改了 `REVIEW.md`（首行标记 + 本段）。H3 回退实验用 `/tmp` 备份还原，`sha256sum` 核对一致。

### R7 核对（代码 + 测试）

| 检查点 | 结论 | 证据 |
|---|---|---|
| `safe_component` 三分支 | **通过** | `store.rs:166-178`。① 空串 → `"_"`（`:171-172`）；② `out == s`（无字符被替换，即仅 unicode 字母数字/`-`/`_`）→ 原样返回（`:173-174`）；③ 发生过替换 → `format!("{out}-{:08x}", fnv1a64(s.as_bytes()) as u32)`（`:176`），取 fnv1a64 低 32 位 8 位十六进制。`String == &str` 编译通过（全量测试绿）。 |
| `fnv1a64` 可见性 | **通过** | `store.rs:2` `use crate::graph::fnv1a64;`；`graph.rs:348` `pub fn fnv1a64(bytes: &[u8]) -> u64`，同 crate 可引用。 |
| 未变分支不存在 `..` / 路径逃逸 | **通过** | 未变分支只可能含 `is_alphanumeric()`（unicode 字母数字）与 `-`/`_`，`.`、`/`、`\` 均会被替换成 `_`，故 `..` 不可能保留在 `out == s` 的结果里；被替换分支 `{out}-{8hex}` 同样只含清洗后字符 + `-` + hex，也不含 `..`。既有 `evil` / `evil_tag` 断言（`graph_flow.rs:693-698`）在测试中通过。 |
| `write_artifact` / `write_artifact_tagged` 均过它 | **通过** | `store.rs:115` `safe_component(task_id)`；`store.rs:134-135` `safe_component(task_id)` + `safe_component(tag)`。全仓仅此两处调用（`grep` 确认）。 |
| 既有产物名不变 | **通过** | 干净 id（`out`、`bot`、`pool-<botId>`、`t1`、`a_b`）走 `out == s` 分支原样返回；`p3_flow.rs:381/383/620/629` 的 `bot-1.md` / `out-1.md`、`p6_pool.rs:235/242-243/295-296` 的 `out-1.md` / `pool-{botId}-1.md` 均通过（bot id 形如 `bot-{hex}-{hex}`，`bots.rs:15`，全为干净字符）。`p5_graph_edit` / `p6_pool` 的 `artifact_names` 读目录断言不受影响。 |
| 新断言真能鉴别撞名 | **通过** | `graph_flow.rs:704-715`：`write_artifact_tagged("p1","t1","a/b",1,"x")` 与 `"a_b"` 的路径 `assert_ne`（`:706`）；`under` 文件名仍为 `t1-a_b-1.md`（`:707`）；`slash` 文件名以 `t1-a_b-` 开头、以 `-1.md` 结尾且 != `t1-a_b-1.md`（`:709-712`），实际形如 `t1-a_b-<8hex>-1.md`；同一原文重复调用路径一致（`:714-715`）。H3 回退下 `:706` 失败，证明断言确实卡住撞名。 |
| README / VERIFICATION 与实现一致 | **通过** | `rust/README.md:314-316` 描述短 hash 后缀与干净 id 保持原名，与 `store.rs:166-178` 一致；`VERIFICATION.md:486-525` 的交付物 / 实测 / H3 表 / 缺口与本次实测一致；总数仍 86（graph_flow 23 / p2_parity 23 / p3_flow 13 / p5_graph_edit 4 / p6_pool 13 / runtime_flow 10），p6_pool 仍 13。 |

### 实际跑过的命令与结果

```
cd "E:/第二电脑/Muse desk/muse-desk/rust"
cargo test --offline -p musedesk-core -p musedesk-runtime \
  --config 'source.tuna.registry="sparse+https://mirrors.tuna.tsinghua.edu.cn/crates.io-index/"'
→ EXIT=0
  graph_flow 23 / p2_parity 23 / p3_flow 13 / p5_graph_edit 4 / p6_pool 13 / runtime_flow 10
  合计 86 passed, 0 failed（测试数不变）

node scripts/ui_smoke.mjs
→ EXIT=0  "103 passed, 0 failed, 103 total"（注意：脚本位于 rust/scripts/ui_smoke.mjs，需在 rust/ 下执行）
```

H3 回退实验（`cp store.rs /tmp/store.rs.rev5.bak` → 把 `store.rs:173-177` 的 `else if out == s { out } else { format!(…) }` 改成 `else { out }` → 跑单测 → `cp` 还原 → `sha256sum` 核对 → 全量重跑）：

```
cargo test --offline -p musedesk-core --test graph_flow \
  --config 'source.tuna.registry="sparse+https://mirrors.tuna.tsinghua.edu.cn/crates.io-index/"' store_roundtrip
→ EXIT=101  FAILED
  test store_roundtrip ... FAILED
  panicked at crates\musedesk-core\tests\graph_flow.rs:706:5:
  assertion `left != right` failed: a/b and a_b must not overwrite each other
    left:  "…\Temp\musedesk-core-test-33104\projects\p1\artifacts\t1-a_b-1.md"
    right: "…\Temp\musedesk-core-test-33104\projects\p1\artifacts\t1-a_b-1.md"
```

与 `VERIFICATION.md:517` 的 H3 表一致。还原后 `store.rs` sha256 = `f5848fa80a339e8271394c63c97a6d7cfe07f6ce897a95be801b5756e5049eea`，与备份一致（`diff -q` 无差异）；全量重跑 `cargo test` → EXIT=0，仍 86 绿（23/23/13/4/13/10）。`git status --short` 仅原有 4 个未提交改动 + 本次 `REVIEW.md`。

### 残余风险 / 建议（均非阻断）

- **R7 已关闭**：清洗后撞名的两个 id 现在落到不同文件名（清洗后名 + 原文 fnv1a64 低 32 位 8 hex），有新断言 + H3 回退管住，README / VERIFICATION 已同步。
- **R3（F4 残余）**：仍在，未动（全 unknown/disabled 的池子仍按 `Err` 走 reducer 重试，每次重试计 1 dispatch）。
- **R4（F10 升级副作用）**：仍在，未动（`role_salt` 4 元组导致旧 `state.json`/`cache.json` 一次性失效）。
- **R5（F2 边缘）**：仍在，未动（`load_state` 的 `max(project, state)` 不缩小上限）。
- **R6（F5 残余）**：仍在，未动（循环内事件写失败仍整池 `Err` 重试，无独立断言）。
- **R8（全失败重试记账）**：仍在，未动（全失败重试每次再记 `Fanout` `planned-1`）。
- **R9（极低）**：仍在，未动（`criteria` 对象 `out` 为 `null`/空串、`text` 非空时不回落 `text`，直接回退 `config.criteria`）。
- **R10（新观察，极低）**：空串分支仍直接返回 `"_"`（`store.rs:171-172`），与干净 id 字面量 `"_"` 撞名（`safe_component("") == safe_component("_") == "_"`）——这是 R7 之前的既有行为，非本次引入；同样 `a/b` 的 `a_b-<8hex>` 理论上可能与某个字面就叫 `a_b-<同 hash>` 的干净 id 撞名（2^-32 级，VERIFICATION 已如实列为缺口）。如需彻底消歧，可让空串也带 hash（如 `_-<8hex>`）或对所有含 `-<8hex>` 结尾的干净 id 也追加标记；实用上可忽略，不阻断。
- **测试侧（非阻断）**：新断言未直接断言 `slash` 的 hash 具体值（只断言前缀/后缀/不等），若 fnv1a64 实现意外变化不会报警，但确定性断言（`:714-715`）与 H3 已足够；未覆盖 `task_id` 侧（只测了 `tag`）的撞名分支，实现上同一函数，风险极低。

## § rev6 — 残余项收口增量复审（PASS）

**结论：PASS。** rev5 留下的 7 条残余（R3/R4/R5/R6/R8/R9/R10）本轮逐条成立：R3/R5/R9/R10 代码 + 新断言关闭，R8 以断言钉住现状，R4/R6 如实记为文档/已知缺口；未发现新的阻断或中等问题。本轮我只改了 `REVIEW.md`（首行标记 + 本段）；三处对照实验（H5/H6/H7）均用 `/tmp` 备份还原，`sha256sum` 与 `diff -q` 核对字节一致，`git diff --stat` 与复审开始时完全一致（7 files, +375/−34）。

### 逐条核对

| 项 | 结论 | 证据 |
|---|---|---|
| **R3 确定性失败不重试** | **已关闭** | `graph.rs:302-307` 新增 `#[serde(default = "default_retryable")] retryable: bool`，`default_retryable() -> true`（`:353-357`）；reducer 闸 `graph.rs:680` `if *retryable && r.attempt < r.max_attempts {` → 否则落 `else`（`:701-711`）置 `Failed` / `node.failed`，随后 `enqueue_ready` + `check_terminal` 照常跳过下游并置 `project.failed`。executor 侧：`NodeFail { msg, retryable }`（`executor.rs:96-125`，`From<String>` 默认 retryable → 覆盖 `run_pool` 里 `record_event_bot(...)?`、`unknown node` 的 `?`）；`run_node` `outcome: Result<Value, NodeFail>`（`:300`），纯节点 / runner / `finalize_output` 全走 `NodeFail::retryable`（`:307-317`），`NodeFailed { error: err.msg, retryable: err.retryable, .. }`（`:343-348`，部分移动后读 `bool` 合法）。`run_pool` 的 `NodeFail::config`：`botIds` 含非字符串（`:626`）、非数组（`:633`）、`no bots configured`（`:643`）、`planned == 0` 新短路（`:658-665`，在 `Fanout` 计费之前，无 charge）→ 非重试；`ok == 0` 仍 `NodeFail::retryable`（`:782`）。`planned == 0` 短路不破坏既有语义：`planned` 只数「已知 + enabled」，既有 `pool_rejects_bad_bot_ids_...`(a) 的 `must be an array` 断言、`pool_all_failed_...`（2 bots × 2 attempts = 4 calls，仍 retryable）、(b)(c)（1 enabled + 1 unknown/disabled → `planned == 1`，仍走候选）全绿。 |
| **R3 JSON 形状** | **通过（实测）** | 在 `/tmp/serdechk` 建临时 crate 直接依赖 `musedesk-core` 实测：`{"kind":"node_failed","node_id":"n1","error":"boom","now":7}`（缺 `retryable`）→ `NodeFailed { retryable: true }`；显式 `false` 保留 `false`；重新序列化为 `{"kind":"node_failed",…,"retryable":true,"now":7}`。旧 payload 语义不变，形状变化已在 `VERIFICATION.md` 缺口里如实列出。 |
| **R5 改项目预算重置窗口** | **已关闭** | `executor.rs:186-194`：`st.budget_window != project.max_dispatches` → 新窗口 `budget_window = project.max_dispatches`、`max_dispatches = max(dispatches, project.max_dispatches)`；相等时保留 `Resume` 扩过的上限（`max(project, state)`）。既有 `pool_overrunning_the_budget_pauses_and_resume_grants_another_window` 仍绿：resume 后 `budget_window == 3 == project.max_dispatches` → 走 `else`，`max_dispatches` 仍 8（`p6_pool.rs:662-663` 断言通过）。新测试 `editing_the_project_budget_resets_the_window_on_reload` 24→8→3 三态都断言（`:1008-1041`）。 |
| **R5 旧 `budget_window == 0` state** | **通过（不退化）** | `budget_window` 的 `#[serde(default)]` 是给 `02ad669` 之前写的 `state.json` 用的；而同一提交把 `role_salt` 改成 4 元组，这类旧 state 在 `load_state` 开头的 `st.role_salt != salt` 就被判 `None`（回落到新建 state，`budget_window = max_dispatches`），因此新分支的 `0 != project.max_dispatches` 只会走「已失效、不会被采用」的路径；正常 P6 state 的 `budget_window` 恒 ≥1（`GraphState::new` 取 `max_dispatches`，`graph.rs:263`）。 |
| **R8 全失败重试重复计 Fanout** | **保持现状 + 已钉住** | `p6_pool.rs:873-878` 断言 `dispatches == 5`（in 1 + attempt1 2 + attempt2 2），`README.md:268-271` 写明每次重试重新计 `Fanout`，`VERIFICATION.md` 列为「只钉现状、未改语义」——如实。 |
| **R9 `out` 空回落 `text`** | **已关闭** | `executor.rs:494-501`：`pick(k) = o.get(k).map(value_to_text).filter(!trim().is_empty())`，`pick("out").or_else(|| pick("text"))`。逐例：`{"out":"安全"}` → `安全`；`{"out":null,"text":"安全"}` → `pick("out")` 得 `""` 被过滤 → 回落 `"安全"`；`{"verdict":"x"}` → 两者皆 `None` → 回退 `config.criteria`；`{"out":42}` 仍 `value_to_text` → `"42"`（与 rev4 一致，非回归）。新 (c) 段 `p6_pool.rs:960-983` 断言 `keywords == ["安全"]`、`out == "这套方案谈安全"`、`score == 1`；任务文本「第三份方案」与前两段不同 → 不命中缓存。 |
| **R10 空串撞 `_`** | **已关闭** | `store.rs:171-174`：空串分支 `format!("_{:08x}", fnv1a64(s.as_bytes()) as u32)` → `_cbf29ce4`；`"_"` 走 `out == s` 原样 → `_-1.md`，两者不再同名。新断言 `graph_flow.rs:749-752` 管住。`..`/路径逃逸性质不变（两分支字符集仍只含 unicode 字母数字 + `-` + `_` + hex）。 |
| **R4 升级说明** | **保持现状 + 已记录** | `rust/README.md:298-301` 写明 `role_salt` 4 元组导致 P6 前 `state.json`/`cache.json` 一次性失效（在途项目回 Idle、`dispatches` 清零、旧 cache 不可达），与 `graph.rs` 的 `role_salt` 计算一致（`02ad669`）。 |
| **R6 循环内事件写失败** | **保持现状 + 已记录** | 行为未变：`run_pool` 内 `record_event_bot(...)?` 经 `From<String> → NodeFail::retryable`（`executor.rs:961-967` 返回 `Result<(), String>`），仍是「整池 `Err`（retryable）→ 重试」，`Fanout` 在循环前记账（`:667-678`）不漏账。`VERIFICATION.md` 如实写「无独立断言、需 Store 故障注入缝，本轮不做」。 |
| **文档一致性** | **通过** | `rust/README.md`：`p6_pool.rs # 15 tests`（`:37`）、`graph_flow +4`（`:337-339`）、R3 三种 config 错误与 `no runnable worker (N configured bot(s), all unknown or disabled)` 文案、R8 的 `in 1 + attempt1 2 + attempt2 2 = 5`、R5 的新窗口公式、R9 的 `out`→`text` 回落、R10 的 `_{8hex}` 均与代码逐字对得上；`VERIFICATION.md` 新增节（`:527-581`）的交付物 / 实测 / H4–H8 表与本次实测一致。 |

### 实际跑过的命令与结果

```
cd "E:/第二电脑/Muse desk/muse-desk/rust"
cargo test --offline -p musedesk-core -p musedesk-runtime \
  --config 'source.tuna.registry="sparse+https://mirrors.tuna.tsinghua.edu.cn/crates.io-index/"'
→ EXIT=0
  graph_flow 24 / p2_parity 23 / p3_flow 13 / p5_graph_edit 4 / p6_pool 15 / runtime_flow 10
  合计 89 passed, 0 failed（86 → 89：+1 graph_flow（R3）、+2 p6_pool（R5、R3））

node scripts/ui_smoke.mjs
→ EXIT=0  "103 passed, 0 failed, 103 total"

cargo build -p musedesk-desktop --offline --config 'source.tuna.registry="sparse+…"'
→ EXIT=0  Finished `dev` profile in 57.15s
```

### 对照实验（抽查 H5 / H6 / H7，均与 VERIFICATION 表逐字对上）

- **H5（R5）**：`cp executor.rs /tmp/executor.rs.rev6.bak` → 把 `load_state` 的 `if/else` 改回旧单行 `st.max_dispatches = project.max_dispatches.max(st.max_dispatches);` →
  `cargo test … -p musedesk-runtime --test p6_pool editing_the_project_budget_resets_the_window_on_reload` → **EXIT=101**
  `panicked at crates\musedesk-runtime\tests\p6_pool.rs:1024:5: assertion left == right failed  left: 24  right: 8`。
  还原后 `executor.rs` sha256 = `9a05ea95eca2ff6bf2c6c280bfda43db4ab7e15f10e57a51a7512aead6c4fc82`，`diff -q` 无差异。
- **H6（R10）**：`cp store.rs /tmp/store.rs.rev6.bak` → 空串分支改回 `"_".to_string()` →
  `cargo test … -p musedesk-core --test graph_flow store_roundtrip` → **EXIT=101**
  `panicked at crates\musedesk-core\tests\graph_flow.rs:751:5: assertion left != right failed: empty id vs literal `_`  left: "…\artifacts\_-1.md"  right: "…\artifacts\_-1.md"`。
  还原后 `store.rs` sha256 = `b309d4ce14cd80291de3131ff2723f9716f084f39998f020be0853acc4e5095f`，`diff -q` 无差异。
- **H7（R3）**：`cp graph.rs /tmp/graph.rs.rev6.bak` → 重试闸改回 `if r.attempt < r.max_attempts {` →
  全量 `cargo test` → **EXIT=101**，`graph_flow` 23 passed / 1 failed：`panicked at crates\musedesk-core\tests\graph_flow.rs:214:5: assertion left == right failed  left: Running  right: Failed`（cargo 在首个失败二进制处停下，故另跑 p6_pool）：
  `cargo test … -p musedesk-runtime --test p6_pool pool_with_no_runnable_worker` → **EXIT=101**
  `panicked at crates\musedesk-runtime\tests\p6_pool.rs:1074:5: assertion left == right failed: no retry attempt was started  left: 2  right: 1`。
  还原后 `graph.rs` sha256 = `b019f90cde03495488981bfa0cf5531a53ea1111b64a521a7f04d4ebcf755d60`，`diff -q` 无差异；全量重跑 **EXIT=0，仍 89 绿（24/23/13/4/15/10）**。

（H4 / H8 未单独复现：H4 与 rev4 的 H2 同属 `merge_judge` criteria 分支、H8 只是把 `extra` 置 0 的计费断路；VERIFICATION 表里这两行的断言文案与现行测试源码一致，未发现对不上之处。）

### 新发现的问题 / 残余（均非阻断）

- **R5 新窗口的上限回退（低）**：`Resume` 扩过的上限在用户改动 `project.max_dispatches` 后会被丢弃——例：`budget_window=3 / max=8 / dispatches=5`，把项目预算 3→4（上调）后重载得 `max = max(5, 4) = 5`，反而比原来的 8 更紧、下一次派发即 `project.budget_exhausted` 暂停。这不是卡死（`resume` 再给一个 4 的窗口 → 9），且与 README「改预算 = 开新窗口、上限不低于已派发」的表述一致；但「上调预算却把可用额度压小」读起来反直觉，可在 P7 顺手把 `else` 语义改成 `max(dispatches, project, 已扩上限 - 已消耗…)` 之类，或在 README 里点一句。
- **R3 的 `planned == 0` 让「运行中被禁用」的项目直接终态（低）**：以前全 unknown/disabled 的池子会烧满 `max_attempts` 次重试再 `Failed`；现在第一次就 `Failed`。`planned == 0` 之前不再有任何计费与 `node.retrying`，与「确定性错误不重试」的意图一致，但若运维中途禁用某 bot 想再启用后继续跑，项目会直接进 `Failed`（`max_attempts` 之外的语义变化）。建议 README 的 R3 段顺带点明「禁用全部 worker 会立即终结项目」。
- **R3 覆盖面**（VERIFICATION 已如实列出，确认属实）：`bot_chat` 的 `unknown bot` / `disabled`、`transform` 模板非法 JSON 等仍 `retryable`；`run_pool` 里 `unknown node` 的 `?` 也仍是 retryable（实际不可达：节点来自图本身）。
- **R6 仍无独立断言**（VERIFICATION 已列缺口）：`record_event_bot` 写失败路径无故障注入缝，只能靠磁盘故障复现；代码路径与 rev5 一致，未被本轮改动改变（`From<String>` 映射到 retryable）。
- **R8 语义未改**（只钉现状）：全失败重试仍重派整池并再计 `Fanout`，`max_attempts × workers` 的派发成本不变。
- **测试侧（低）**：`NodeFailed` 的 `retryable` 缺省值（旧 JSON 无该字段 → `true`）没有仓内断言（我用 `/tmp` 临时 crate 实测通过，建议 P7 在 `graph_flow` 里补一条 `serde_json::from_str` 往返断言）；新 `pool_with_no_runnable_worker_...` 只断言 `no runnable worker` 文案，未断言 `planned == 0` 时 `Fanout` 未计费（当前由 `dispatches == 2` 间接覆盖，尚可）。
- **rev5 的其余残余**：R3/R4/R5/R6/R8/R9/R10 已全部关闭或如实记录；P6 的既有缺口（顺序扇出、真壳端到端多 Bot、vote 严格相等、branch_if 单层键、transform 不转义、4 种 inert kind、候选整体进 state/cache）未变，仍见 P6 修复轮一节。

## § rev7 — rev6 建议收口增量复审（PASS）

**结论：PASS。** rev6「新发现的问题 / 残余」里 3 条代码/测试建议（R5b 上调预算不缩上限、R3 覆盖面、`retryable` 缺省值断言）均已收口，README / VERIFICATION 与实现逐条对得上；未发现新的阻断或中等问题。本轮只改了 `REVIEW.md`（首行标记 + 本段）；4 个对照实验（H9/H10/H11/H12）均用 `/tmp` 备份还原，`diff -q` + `sha256sum` 核对字节一致，`git diff --stat` 与复审开始时完全一致（6 files, +235/−29），未 commit / push。

### 逐条建议结论

| 建议（rev6 原文） | 结论 | 证据 |
|---|---|---|
| **R5b：上调预算不压小已扩过的上限** | **已收口** | `executor.rs:190-203`：`st.budget_window != project.max_dispatches` 时先记 `old_window`，再按方向分两支——上调（`project.max_dispatches > old_window`）`st.max_dispatches.max(project.max_dispatches)`；下调 `st.dispatches.max(project.max_dispatches)`。上调保留 `Resume` 扩过的余量（window 3 / cap 8，上调到 4 仍 8，不再被 `max(dispatches=7, 4)=7` 压小）；下调仍「预算生效、上限不低于已派发」。两支都只增不减，不存在把 cap 压到 `dispatches` 以下导致卡死的新路径（见下「新观察」）。既有 `editing_the_project_budget_resets_the_window_on_reload`（24→8 下调 → cap 8；8→3 下调 → cap `max(5,3)=5`）与 `pool_overrunning_the_budget_pauses_and_resume_grants_another_window`（resume 后 `budget_window == 3 == project.max_dispatches` 走 `else`，cap 仍 8）均绿。新测试 `p6_pool.rs:1044-1095` 断言 `budget_window == 4` 且 `max_dispatches == 8`（含 1094 行文案）。 |
| **R3 覆盖面：确定性失败推广到 `bot_chat` / `transform` / merge** | **已收口，无过度收紧** | `run_pure` 返回 `Result<Value, NodeFail>`（`executor.rs:391-602`）：merge 三兄弟 `no usable candidates`（`:443/458/490`）、`transform` 模板非法 JSON（`:591-595`）、`unknown node`（`:404`）、未处理 kind（`:598-600`）→ `NodeFail::config`；**`OutputFile` 的 `write_artifact`（`:431`）/`record_event`（`:436`）仍是 `String` 经 `From<String>` → retryable**（`:120-124` 把 `String` 映射到 `NodeFail::retryable`），未被误标。`build_request` 返回 `Result<NodeRequest, NodeFail>`（`:805-861`）：`config.botId is required`（`:828`）、`unknown bot`（`:833`）、`is disabled`（`:835-837`）、`unknown node`（`:818`）→ config；`run_node` `Err(e) => Err(e)` 透传（`:325`）。`run_pool` `unknown node` → config（`:625`）；循环内 `record_event_bot(...)?`（`:741/756/774`）返回 `Result<(), String>` → `?` 经 `From<String>` 仍 retryable；`ok == 0` 仍 `NodeFail::retryable`（`:791-796`），runner 错（`:706`）、`empty reply`（`:738`）仍按失败 worker 计入，全失败走 retryable。确定性判断成立：重试复用 `r.inputs` 冻结输入（`graph.rs:685` `let inputs = r.inputs.clone()`），merge/transform/botId 的结果不可能在两次尝试间变化。测试：`p3_flow.rs:592-597` 追加 `attempt == 1` / `dispatches == 2` / `node.retrying` 0 次；`p6_pool.rs:1099-1134` 新 `transform_bad_template_fails_once_without_retry`（Failed、attempt 1、error 含 `not valid JSON`、dispatches 2、无 `node.retrying`、`failed`）。 |
| **`retryable` 缺省值断言** | **已收口** | `graph_flow.rs:840-874` `node_failed_retryable_defaults_to_true_for_old_payloads`：缺字段旧 payload `{"kind":"node_failed","node_id":"n1","error":"boom","now":7}` 反序列化 == `NodeFailed { retryable: true, … }`（依赖 `graph.rs:305-306` `#[serde(default = "default_retryable")]` + `:353-357`）；显式 `false` 解析为 `false`、`to_string` 含 `"retryable":false`、再反序列化往返相等。断言有效：H12 回退即 FAIL（见下）。 |
| **README 说明（禁用全部 worker 立即 Failed / 公式 / 测试数）** | **已收口** | `rust/README.md:258-274`：R3 段改「deterministic failures」，列出 `bot_chat` missing/unknown/disabled、`transform` 非法 JSON、merge `no usable candidates`；runtime 失败（runner 错、空回复、全失败池、artifact/event I/O）仍 retryable；⚠️ 写明「禁用全部 worker → 第一次尝试即 `Failed`、不再重试，需重新启用并改图（改图重置 `state.json`）再跑」（与 `p3_flow` 断言 `project.status == Failed`、`p5_graph_edit` 改图重置 state 一致）。`README.md:299-307` 两支公式与 `executor.rs:193-200` 逐字一致。`README.md:37` `p6_pool.rs # 17 tests`、`:347-352` `p6_pool (17) + graph_flow +5` 并列出新测试名，与实测一致。 |
| **VERIFICATION 新增节** | **与实测一致** | `VERIFICATION.md:583-632`：交付物 / 实测（25/23/13/4/17/10 = 92）/ H9–H12 表 / 缺口，逐项复核通过（见下「对照实验」与「文档核对」）。 |

### 实际跑过的命令与结果

```
cd "E:/第二电脑/Muse desk/muse-desk/rust"
cargo test --offline --config 'source.tuna.registry="sparse+https://mirrors.tuna.tsinghua.edu.cn/crates.io-index/"' \
  -p musedesk-core -p musedesk-runtime > /tmp/rev7_test.log 2>&1; echo EXIT=$?
→ EXIT=0
  graph_flow 25 / p2_parity 23 / p3_flow 13 / p5_graph_edit 4 / p6_pool 17 / runtime_flow 10
  合计 92 passed, 0 failed（89 → 92：+1 graph_flow、+2 p6_pool）——与 VERIFICATION 一致

node scripts/ui_smoke.mjs
→ EXIT=0  "103 passed, 0 failed, 103 total"

（cargo build -p musedesk-desktop 未复跑：本轮无 src 变更影响壳编译，仅 README/VERIFICATION 宣称 EXIT=0，未验证。）
```

### 对照实验（H9–H12 全部复现，与 VERIFICATION 表逐字对上）

- **H9（R5b）**：`cp executor.rs /tmp/executor.rs.rev7.bak` → 上调分支 `st.max_dispatches.max(project.max_dispatches)` 改成 `st.dispatches.max(project.max_dispatches)` →
  `cargo test … -p musedesk-runtime --test p6_pool raising_the_project_budget_keeps_a_resumed_cap` → **EXIT=101**
  `panicked at crates\musedesk-runtime\tests\p6_pool.rs:1094:5: assertion left == right failed: raising the budget never shrinks the cap  left: 7  right: 8`。
  还原后 `executor.rs` sha256 = `a75b4ad74ab9fca7c3d867b8fc135f96093f6a186c51fb56d98f1d81704bbfaa`，`diff -q` 无差异；复跑该测试 ok。
- **H10（R3 覆盖面 / `bot_chat`）**：`executor.rs` `build_request` 的 `NodeFail::config(... bot {bid} is disabled ...)` → `NodeFail::retryable(...)` →
  `cargo test … -p musedesk-runtime --test p3_flow disabled_bot_fails_the_node_without_calling_the_runner` → **EXIT=101**
  `panicked at crates\musedesk-runtime\tests\p3_flow.rs:593:5: assertion left == right failed: no retry attempt was started  left: 2  right: 1`。
  还原后 sha256 同上、`diff -q` 无差异。
- **H11（R3 覆盖面 / `transform`）**：`executor.rs` `run_pure` Transform 的 `NodeFail::config(... not valid JSON ...)` → `NodeFail::retryable(...)` →
  `cargo test … -p musedesk-runtime --test p6_pool transform_bad_template_fails_once_without_retry` → **EXIT=101**
  `panicked at crates\musedesk-runtime\tests\p6_pool.rs:1121:5: assertion left == right failed: no retry attempt was started  left: 2  right: 1`。
  还原后 sha256 同上、`diff -q` 无差异。
- **H12（`retryable` 缺省）**：`cp graph.rs /tmp/graph.rs.rev7.bak` → 去掉 `#[serde(default = "default_retryable")]` →
  `cargo test … -p musedesk-core --test graph_flow node_failed_retryable_defaults_to_true_for_old_payloads` → **EXIT=101**
  `panicked at crates\musedesk-core\tests\graph_flow.rs:847:14: called Result::unwrap() on an Err value: Error("missing field \`retryable\`", line: 0, column: 0)`。
  还原后 `graph.rs` sha256 = `b019f90cde03495488981bfa0cf5531a53ea1111b64a521a7f04d4ebcf755d60`（与 rev6 记录一致，本轮 `graph.rs` 未改），`diff -q` 无差异；复跑该测试 ok。

四行与 `VERIFICATION.md` H9–H12 表的文件:行号、断言文案、`left/right` 数值、serde 错误串全部一致。

### 文档核对

- `VERIFICATION.md:583-632` 的「实测输出」计数（25/23/13/4/17/10，合计 92，89 → 92）、`ui_smoke` 103、`cargo build` EXIT=0 与本次实跑/文件状态一致（desktop build 未复跑，见上）。
- `rust/README.md:37`（p6_pool 17）、`:347-352`（graph_flow +5 且列出的 5 个测试名都在 `graph_flow.rs` 里）、`:258-274`（R3 文案、⚠️、retryable 列表）、`:299-307`（R5b 两支公式）与 `executor.rs` 逐条对得上，未发现残留旧计数（README 内无 `15 tests` / `+4` 字样）。
- `VERIFICATION.md` 缺口列表（`merge_*` / `botId is required` / `unknown bot` 无独立断言、OutputFile I/O 未测、Failed 后需改图）与测试源码实际一致，如实。

### 新发现的问题 / 观察（均非阻断）

- **R5b 上调分支不夹 `dispatches`（极低，仅记录值差异）**：overrun 场景（`dispatches = 5`、`cap = 3`、paused）把预算 3→4 上调后，上调分支给 `max(3, 4) = 4 < dispatches = 5`（旧公式给 `max(5,4)=5`）。两者行为等价：reducer 闸是 `st.dispatches >= st.max_dispatches`（`graph.rs:456`），4 和 5 都是「仍暂停」；`Resume` 一律给 `dispatches + budget_window = 5 + 4 = 9`（`graph.rs:605-612`），不依赖旧 cap。仅 `state.json` 里记的 cap 值小 1，无功能影响，不改。
- **`merge_*` 的 `no usable candidates` 非重试无独立断言**：`executor.rs:443/458/490` 改 `NodeFail::config`，但没有测试断言该分支 `attempt == 1`（`VERIFICATION.md` 缺口已如实列出；逻辑与 `transform` 同路径，由 `p6_pool::transform_bad_template_...` 间接覆盖 `run_pure` 的 config 通路）。
- **`bot_chat` 的 `config.botId is required` / `unknown bot` 无独立断言**：与 `disabled` 同函数同模式，仅 `disabled` 有测试（`VERIFICATION.md` 已列）。
- **`OutputFile` I/O 仍 retryable、无测试**：代码确认经 `From<String>` 走 retryable（`:431/:436`），需磁盘故障注入才能测，`VERIFICATION.md` 已列缺口。
- **`cargo build -p musedesk-desktop` 未复跑**：本轮改动不含 `apps/desktop` 与 `musedesk-desktop` 源码，且 `cargo test` 已重编 core/runtime；VERIFICATION 的 EXIT=0 未独立验证。
- **剩余残余（同 rev6，均非阻断）**：R6（循环内事件写失败整池重试、无独立断言）、R8（全失败重试重计 `Fanout`，只钉现状）、R4（`role_salt` 4 元组旧 state/cache 失效，已记录）、`safe_component` 2^-32 级 hash 碰撞、以及 P6 既有缺口（顺序扇出、真壳未端到端实跑多 Bot 图、vote 严格相等、branch_if 单层键、transform 不转义、4 种 inert kind、候选整体进 state/cache）——本轮均未触碰，保持如实记录。

## § rev8 — P7 缺口补齐复审（PASS）

**结论：PASS。** 本轮 8 个文件的改动（+898/−73）我逐 hunk 读过，`VERIFICATION.md` P7 节与 `rust/README.md` P7 节的关键错误串、公式、计数与实现逐条对得上；4 个对照实验（E6 / E11 / E13 / E14）用 `/tmp` 备份还原复现，输出与 VERIFICATION 表逐字一致，还原后 `sha256sum` + `cmp` 字节一致、`git diff --stat` 与复审开始时完全相同。未发现阻断或中等缺陷；新发现均为非阻断观察（占位符二次替换、`input_file` 端口类型限制、`subgraph` 覆盖子项目持久化状态等）。本轮只改了 `REVIEW.md`（首行标记 + 本段），未 `git add` / `commit` / `push`。

### 实测（本轮独立跑的）

```
cd "E:/第二电脑/Muse desk/muse-desk/rust"
cargo test --offline -p musedesk-core -p musedesk-runtime \
  --config 'source.tuna.registry="sparse+https://mirrors.tuna.tsinghua.edu.cn/crates.io-index/"' \
  > /tmp/rev8_test.log 2>&1; echo EXIT=$?
→ EXIT=0
  graph_flow 25 / p2_parity 23 / p3_flow 13 / p5_graph_edit 4 /
  p6_pool 22 / p7_kinds 9 / runtime_flow 10  = 106 passed, 0 failed

node scripts/ui_smoke.mjs | tail -3
→ "103 passed, 0 failed, 103 total"  EXIT=0

cargo build -p musedesk-desktop --offline --config '…tuna…' | tail -3
→ Finished `dev` profile … in 1m 09s   EXIT=0（顺带复跑，与 VERIFICATION 一致）
```

计数与 VERIFICATION 一致：106 = 25+23+13+4+22+9+10（P6 时 92，+5 p6_pool、+9 p7_kinds）。`p7_kinds.rs` 9 个测试名都在（input_file / loop_map / trigger / subgraph ×3 / judge_bot / transform_escapes / branch_if）；`p6_pool.rs` 新增 5 个（merge no-candidates 三兄弟、bot_chat config、OutputFile I/O retryable、R6 池内事件失败、R5b overrun）。

### 对照抽查（E6 / E11 / E13 / E14 复现，逐字对上）

备份与起始哈希：`executor.rs` = `4cb6c8bbdc01ff7d9df63a1dbd8766a534e2fda85fe9c7778578c1aca0117a2d`，`store.rs` = `56e06bad0fb063351df7290f4602e419f382610d2176430503e895e9a309d4eb`，`catalog.rs` = `fedca274059392e4c1abc3da27635c4ab3e64fdabe19e71ac4606a381361625f`（与 VERIFICATION 记的 `4cb6c8bb…` / `56e06bad…` / `fedca274…` 前缀一致）。

- **E6（input_file `..` 守卫）**：删掉 `resolve_project_path` 的 components 循环 →
  `cargo test … -p musedesk-runtime --test p7_kinds input_file` → **FAILED**
  `panicked at crates\musedesk-runtime\tests\p7_kinds.rs:207:9: assertion left == right failed: dotdot: no retry attempt was started  left: 2  right: 1`
  与 VERIFICATION 表一致（`:207` / `dotdot: no retry attempt was started` / 2 vs 1）。还原后 `sha256sum` = `4cb6c8bb…`、`cmp` 字节一致。
- **E11（judgeBotId 路由）**：`if self.judge_bot_id(node_id).is_some()` → `if false && …` →
  `… --test p7_kinds judge_bot` → **FAILED**
  `panicked at crates\musedesk-runtime\tests\p7_kinds.rs:536:5: assertion left == right failed  left: Null  right: 2`
  与表一致。还原后 `4cb6c8bb…`、`cmp` 字节一致。
- **E13（branch_if 点路径）**：`lookup_field(&v, &field)` → `v.get(&field)` →
  `… --test p7_kinds branch_if_follows` → **FAILED**
  `panicked at crates\musedesk-runtime\tests\p7_kinds.rs:700:5: assertion left == right failed: the dotted path matches  left: Skipped  right: Done`
  与表一致。还原后 `4cb6c8bb…`、`cmp` 字节一致。
- **E14（safe_component 16 hex）**：`store.rs` 两处 `{:016x}` → `{:08x}` + `as u32` →
  `cargo test … -p musedesk-core --test graph_flow store_roundtrip` → **FAILED**
  `panicked at crates\musedesk-core\tests\graph_flow.rs:758:5: assertion left == right failed: full 64-bit hash suffix: t1-a_b-0468cf61-1.md  left: 8  right: 16`
  与表一致（连 `t1-a_b-0468cf61-1.md` 都相同）。还原后 `store.rs` = `56e06bad…`、`cmp` 字节一致。

另：把 VERIFICATION 表里 E1/E2/E4/E5/E6/E13/E14 的行号与源码断言行对了一遍——`p6_pool.rs:1251 / 1298 / 1383 / 1448`、`p7_kinds.rs:207 / 700`、`graph_flow.rs:758` 全部命中对应断言（不是抄错的行号）。E10（栈溢出）未复跑（会让测试进程以 0xC00000FD 崩掉，风险高）；其守卫本身由 `subgraph_mutual_recursion_stops_at_the_depth_limit` 通过 + 代码 `depth >= MAX_SUBGRAPH_DEPTH`（`executor.rs:920`）双重支撑。

### 文档核对（逐条对代码）

- `catalog.rs:41` `is_executable = NodeKind::ALL.contains(&kind)`，`domain.rs:93` `ALL: [NodeKind; 14]` → 14/14；`graph_flow.rs:819-852` 断言 14 项可执行 + `inert.is_empty()`。✔
- `input_file`（`executor.rs:660-681, 757-772`）：错误串逐字一致——`input_file {id}: config.path is required` / `path {rel} must be relative to the project directory` / `path {rel} must stay inside the project directory` / `input_file {id}: cannot read {rel}: {e}`（retryable）；输出 `{ out, path, bytes }`，`bytes = text.len()`（UTF-8 字节数，测试断言一致）。✔
- `loop_map`（`:682-737`）：`list` 接受数组 / JSON 数组字符串 / `null`；错误串 `loop_map {id}: list input must be a JSON array`；`maxItems` 默认 10、`.max(1)`；模板优先级 port → config → `"{{item}}"`；替换顺序 `{{item_json}}` → `{{item}}` → `{{index}}`；输出 `{ out, count, truncated }`。✔
- `trigger_schedule`（`:738-748`）：`{ out: now.to_string(), firedAt: now, cron }`。✔
- `subgraph`（`:898-999`）：`projectId`/`project_id`；自引用 → `cannot reference itself`；`depth >= 3` → `nesting deeper than 3 levels`；`load_project` 失败 → `cannot load project {pid}: …`；`Executor::nested`（fresh `GraphState::new`、空 cache、独立 notifications、`depth+1`）；`Fanout { extra: child.state.dispatches }` 计费；child failed → retryable `subgraph {id}: project {pid} failed ({n} dispatch(es))`；未 completed → config `did not complete (paused / waiting for a human decision)`；单 sink 取 `out` 端口值、多 sink `{sinkId: value}`；输出 `{ out, projectId, dispatches }`。✔
- `merge_judge` judge bot（`:372-378, 774-897, 1438-1451`）：`judgeBotId`/`judge_bot_id` 非空才路由；unknown/disabled/no-usable-candidates → config；`chat_request_for(node_id, title, config, judge_inputs, attempt, &bot)`（`req.kind = BotChat`、`bot_id`/`account_id`/`prompt` 都填）；`parse_choice` 取首个 ASCII 数字串且 `1..=n`；错误串 `merge_judge {id}: judge bot {bid} did not name a candidate number (1..={n}): "…"`（`{:?}` 引号 + 截断 120 字符）；输出含 `out/choice/judge/score/keywords/scores[{botId,score,choice}]`。✔（`scores[idx]` 安全：`choice` 已由 `parse_choice(body, picked.len())` 夹在 `1..=len`）
- `transform`（`:626-659`）：`in_json`（解析 JSON 否则 JSON 引号串）→ `in_str`（`to_string` 去首尾引号）→ `in`（raw），顺序与文档一致；`quoted[1..len-1]` 两端必为 ASCII 引号，切片不会 panic。✔
- `branch_if` 点路径（`:1422-1434`）：先顶层精确键、再按 `.` 逐段走对象、空段返回 `None`。✔
- R5b（`:243-253`）：`st.max_dispatches.max(project.max_dispatches).max(st.dispatches)` 与文档公式逐字一致；测试场景 dispatches 5 / cap 3 → 上调 4 → cap 5、仍 paused → resume 9。✔
- R6 测试缝（`:139-145, 205-208, 1364-1390`）：字段 `depth`/`event_writes`/`event_fail_at`，`fail_event_write_at(n)` 清零计数并置 `Some(n)`，`record_event_bot` 第 n 次返回 `Err("injected event write failure")` 并复位。✔
- `safe_component`（`store.rs:166-179`）：`_{:016x}` / `{out}-{:016x}`，完整 64 位 FNV-1a；`graph_flow.rs:753-770` 断言 16 hex + 空 id 长度 1+16+5。✔
- `ui_smoke.mjs`：4 个 fixture kind `false → true`；断言改为 0 个 `.reducer-only`。`apps/desktop/ui/app.js:627` 仍按 `info.executable` 加该类，断言不是空转（真回归会数出 14）。✔
- 计数：`README.md` `graph_flow 25 / p6_pool 22 / p7_kinds 9`、`103 assertions`、`Total Rust tests: 106 (was 92)` 与实测一致。✔

### 新发现的问题 / 观察（均非阻断）

- **占位符二次替换（低，静态分析，未实跑）**：`transform` 是串行 `.replace`（`executor.rs:649-652`），替换进去的内容会被后续 `replace` 再扫一遍。例：输入 `a {{in}} b` + 模板 `{"v":"{{in_str}}"}` → `in_str` 先产出 `a {{in}} b`，随后 `.replace("{{in}}", raw)` 把它扩成 `{"v":"a a {{in}} b b"}`；输入含 `{{in_str}}` 而模板用 `{{in_json}}` 同理。`loop_map`（`:730-733`）同型：item 文本含 `{{index}}`（或 `{{item}}` 出现在 `item_json` 里）会被二次替换。建议单遍扫描替换（或先分段再拼接）。现有测试不覆盖此边界。
- **`input_file` 出端口是 `file`，几乎接不进任何节点（中低，设计缺口）**：`domain.rs:170` `InputFile => out: File`，而 `graph.rs:113-118` 只对 `Any` 放行类型不等——`file → text/json` 全部被 `validate` 拒。所以 `input_file` 只能接 `output_file.content` / `human_gate.in` / `subgraph.in`，接不了 `transform` / `bot_chat` / `loop_map`。节点本身可执行、测试也绿，但「文件输入」在实际图里基本用不起来；后续可把 `File` 视为 `Text` 兼容或改端口类型。
- **`subgraph` 覆盖子项目持久化状态 + 每次父运行都重跑子图（低，已部分记录）**：`Executor::nested` 用 `GraphState::new` + 空 cache（`executor.rs:181, 191`），子执行 `advance` 会 `save_project` / `save_state` / `save_cache`（`:322-327`）——一个此前 `Paused`/`Completed` 的子项目被父图一跑就重置成本次结果，`cache.json` 也只写本次内存里的条目。VERIFICATION/README 已写「fresh GraphState、空 cache」「子图失败重试会重新跑整张子图」，但「覆盖子项目 state.json / 状态」这半句没写。非阻断，建议补一句文档。
- **`input_file` 路径校验是纯词法（低）**：`resolve_project_path` 不 `canonicalize`（`:757-772`），项目目录内若已有指向外部的符号链接会被 `read_to_string` 跟随。图 JSON 本身造不出 symlink，风险低；要更紧可 `canonicalize` 后校验前缀。
- **`p7_kinds.rs:193` 的 `abs` 用例是 Windows-only 断言（低）**：`/etc/passwd` 在 Windows 上不是绝对路径（components 有 `RootDir` → 走 `must stay inside`），在 Linux/macOS 上是绝对路径 → 实际报 `must be relative to the project directory`，该断言会挂。仓是 Windows 目标，记录即可。
- **README 两处小误差（低，文档）**：`README.md` P7 节写 `resolve_project_path` 拒绝绝对路径并报 `… must stay inside the project directory`——实际绝对路径报 `must be relative to the project directory`（VERIFICATION 写的是对的）；`loop_map` 写「`list` input must be a JSON array of strings」——实现接受任意 JSON 数组（非字符串元素 `to_string()` 兜底），且非数组分支错误串带 `, got {other}` 后缀（`executor.rs:696`），文档引的精确串少了这段。
- **`run_judge` 会写 artifact（低，未记录）**：`run_judge` 调 `finalize_reply(node_id, None, attempt, out)`，而 `parse_output_contract` 的 `raw` 是全文（`contract.rs:42`），所以每次裁判调用都会写 `artifacts/<mergeNodeId>-<attempt>.md` 并产生 `node.artifact` 事件。无害（审计痕迹），文档未提。
- **`subgraph_mutual_recursion` 断言偏弱（低，测试）**：`p7_kinds.rs:476-478` 只断言 `sg.state == Failed`、`attempt >= 1`、`failed`，没有钉 `nesting deeper than 3 levels` 文案和 `attempt == 2`；守卫本身由 E10 的栈溢出反证 + 现有通过兜着。
- **`run_subgraph` 计费在 `child.start` 之后（极低）**：`executor.rs:925` 先 `child.start(...)?` 再 `Fanout` 计费，若子项目保存/事件 I/O 报错返回 `Err`，子图已花的 dispatches 不会记到父账上。仅 I/O 错误路径，可忽略。
- **`MAX_SUBGRAPH_DEPTH` 注释与语义（极低）**：注释写「A → B → C」，实际 depth 0/1/2 都能再往下开一层（A→B→C→D，D 的子图节点才报错），多一层，无害。
- **`catalog.rs:26-27` 字段注释未更新（极低）**：`NodeKindInfo.executable` 的 doc 还只列 P7 之前的 kind（函数注释 `:33-35` 已更新）。

（E10 未复跑、`p7_kinds.rs` 里 `subgraph` 深度/递归相关只做了代码走查；其余 E1–E15 的还原哈希与 `VERIFICATION.md` 末尾记录的 `4cb6c8bb…` / `56e06bad…` / `fedca274…` 一致，本轮我自己复跑的 4 个实验全部字节还原。）


## § rev9 — P7 收口（Rust CI + release 指向 Tauri）复审

**结论：PASS。** 5 个文件的改动逐 hunk 读完；两个 workflow 的 YAML 按行核对，未发现缩进/键名/`${{ }}`/glob 路径问题；`cargo test` 106 绿、`ui_smoke` 103 绿（从仓库根执行）与 `VERIFICATION.md` 一致；唯一一条对照实验（E9-CF）精确复现，输出与表逐字相同，还原后 `executor.rs` sha256 `4cb6c8bb…` 与备份 `cmp` 字节一致。未发现阻断或中等问题，新发现均为非阻断观察（见末节）。本轮只改了 `REVIEW.md`（首行标记 + 本段），未 `git add` / `commit` / `push`，未留下任何其他文件的改动。

### 实测（本轮独立跑的）

```
cd "E:/第二电脑/Muse desk/muse-desk/rust"
cargo test --offline -p musedesk-core -p musedesk-runtime \
  --config 'source.tuna.registry="sparse+https://mirrors.tuna.tsinghua.edu.cn/crates.io-index/"'
→ EXIT=0
  graph_flow 25 / p2_parity 23 / p3_flow 13 / p5_graph_edit 4 / p6_pool 22 / p7_kinds 9 / runtime_flow 10
  = 106 passed, 0 failed（与 VERIFICATION 一致）

cd "E:/第二电脑/Muse desk/muse-desk"        # 注意：从仓库根跑，不是 rust/
node rust/scripts/ui_smoke.mjs 2>&1 | tail -3
→ EXIT=0  "103 passed, 0 failed, 103 total"

cargo metadata --locked --offline --format-version 1 > /dev/null   → EXIT=0（lockfile 与 manifest 同步）
cargo check --locked --offline -p musedesk-desktop                 → EXIT=0  Finished `dev` profile in 18.70s
```

### 对照抽查（E9-CF 复现 + 还原）

| 项 | 实测 |
|---|---|
| 备份 | `cp executor.rs /tmp/executor.rs.rev9.bak`；sha256 = `4cb6c8bbdc01ff7d9df63a1dbd8766a534e2fda85fe9c7778578c1aca0117a2d`（与 VERIFICATION 记的 `4cb6c8bb…` 一致） |
| 回退 | 删掉 `resolve_project_path`（`executor.rs:760-762`）的 `if p.is_absolute() { return Err(format!("path {rel} must be relative to the project directory")); }` 三行 |
| 结果 | `cargo test --offline -p musedesk-runtime --test p7_kinds` → **EXIT=101**：`input_file_reads_a_project_relative_file_and_rejects_escapes ... FAILED`，`panicked at crates\musedesk-runtime\tests\p7_kinds.rs:214:9: abs: input_file src: path C:/Windows/win.ini must stay inside the project directory`，`8 passed; 1 failed` —— 行号 214、文案、`C:/Windows/win.ini` 与 VERIFICATION 表逐字一致 |
| 还原 | `cp` 回备份 → sha256 仍 `4cb6c8bb…`、`cmp` 无差异（`CMP_IDENTICAL`）；全量重跑 `cargo test` → EXIT=0，仍 106 绿（25/23/13/4/22/9/10） |

`git diff --stat -- 'rust/crates/*/src'` 为空；`rust/crates/musedesk-runtime/src/executor.rs` sha256 = `4cb6c8bb…`（claims 5 成立）。

### YAML 核对

- **`rust-ci.yml`**：`name` / `on`（`push.branches: [main]` + 两条 `paths`、`pull_request.paths`、`workflow_dispatch`）/ `permissions: contents: read` / `concurrency` 结构合法；默认分支确为 `main`（`git symbolic-ref --short HEAD` = main，`origin/HEAD -> origin/main`），push 触发能命中。`jobs.rust-tests` 的 `strategy.fail-fast: false` + `matrix.os: [windows-latest, ubuntu-latest]` 写法正确，steps 4/6 空格缩进、`working-directory: rust`、`uses`/`with` 层级都对；`cat -A` 确认无 tab、无 CR。
- **`desktop-build`**：`cargo build --locked -p musedesk-desktop`（`working-directory: rust`）；上传路径 `rust/target/debug/musedesk-desktop.exe` 是相对 `GITHUB_WORKSPACE`（不受上一步 `working-directory` 影响），与构建产物位置一致；`if-no-files-found: error` ✓；artifact 名 `musedesk-desktop-debug-windows` 与 release.yml 三个都不撞。
- **`release.yml`**：`build-tauri-windows` 插在 `build-macos` 与 `publish-release` 之间，job 键 2 空格 / `steps` 4 / step 项 6，缩进与既有 job 一致（`awk … | cat -A` 逐行核过）；`shell: bash` 在 windows-latest 合法（Git Bash）；staging 步骤在仓库根 `mkdir -p release && cp rust/target/release/musedesk-desktop.exe "release/MuseDesk-Tauri-${TAG_NAME:-dev}-win-x64.exe"`，与上传 glob `release/MuseDesk-Tauri-*-win-x64.exe` 匹配，`if-no-files-found: error` ✓；artifact 名 `musedesk-tauri-windows` 与 `musedesk-windows` / `musedesk-macos` 不撞；`publish-release.needs` 已加上它，`download-artifact@v4` 的 `merge-multiple: true` 会把它与 Electron 产物一起平铺到 `release-assets/`，再由 `files: release-assets/*` 挂到 Release（文件名互不冲突）。Electron 两个 job 零改动，`publish-release` 只改了 `needs` 一行（`git diff` 确认）。
- **`${{ }}`**：`${{ matrix.os }}` / `${{ github.ref }}` / `${{ github.ref_name }}` 用法正确；`${TAG_NAME:-dev}` 是 bash 默认值语法（在 `shell: bash` 步骤内），不是 GH 表达式，正确。
- **`--locked` 可行性（E 项）**：`cargo metadata --locked --offline` EXIT=0 → `rust/Cargo.lock`（已入库，`git ls-files` 确认，`version = 4`）与 manifest 同步；lock 里 403 个包全部是 `registry+https://github.com/rust-lang/crates.io-index`（无 git/path 变体源），CI 用默认 crates.io 解析不会触发 `--locked` 失败；本机 tuna 镜像下 `cargo check --locked -p musedesk-desktop` 也 EXIT=0，说明桌面壳的 tauri 依赖同样在 lock 里。

### Linux 风险核对（D 项）

- **平台相关断言**：全仓 grep（`C:/`、反斜杠、`\r\n`、`cfg(`、`std::os::`、`Command::new`、`is_absolute`）只命中两处：`p7_kinds.rs:194`（本次已改的 `cfg!(windows)` 分支）与 `runtime_flow.rs:161`（`PathBuf::from("C:/data/musedesk")` 只做 `join` 后 `assert_eq`，不碰文件系统，Linux 同样通过）。src/tests 里没有任何 `#[cfg(...)]` / `std::os::*` 平台专用代码，没有外部进程调用，没有网络监听。
- **路径断言**：产物/状态断言全走 `PathBuf::join`（`graph_flow.rs:724/773`、`p5_graph_edit.rs:108/112`、`p6_pool.rs:163/173`、`p7_kinds.rs:166/412/708`、`p3_flow.rs:625`、`runtime_flow.rs:174`），没有拼 `/` 或 `\` 的字符串比较；`p7_kinds.rs:184` 的 `out["path"] == "notes/brief.txt"` 比的是输入 `rel` 原样回显，两平台相同。
- **rename 语义**：`p6_pool::output_file_io_failure_is_retryable` 在 `artifacts/out-1.md` 建同名目录制造 I/O 失败；`atomic_write`（`store.rs:198-206`）是「写 `.tmp<pid>` 再 `fs::rename`」，Linux 下 rename 到目录同样失败（EISDIR/ENOTDIR），行为一致。
- **`input_file` abs 用例**：Windows 下 `C:/Windows/win.ini` 有前缀 + 根 → `is_absolute() == true`（本轮实测：删守卫后它落进 components 分支报 `must stay inside`，有守卫时报 `must be relative`，证明走的就是 `is_absolute` 分支）；Linux 下 `/etc/passwd` 是绝对路径 ✓。
- **`node rust/scripts/ui_smoke.mjs` 从仓库根**：脚本用 `dirname(fileURLToPath(import.meta.url))` 推 `uiDir`，与 cwd 无关，本轮从仓库根实跑 103 绿 ✓。脚本内 copy `style.css`/`app.js`、改写 `index.html` 全用 `path.join` + `pathToFileURL`，`mkdtempSync(join(tmpdir(), …))` 跨平台，无 Windows 硬编码；`--no-sandbox` 只在 `process.platform === "linux"` 追加，其余参数（`--headless=new`、`--disable-gpu`、`--allow-file-access-from-files`、`--remote-debugging-port`、`--user-data-dir`）在 Linux Chrome 上均有效；浏览器列表 `.filter(Boolean)` 处理了未设环境变量的 `undefined`，`existsSync` 逐个探测，失败文案带 `set CHROME_PATH`。
- **Tauri 构建**：`apps/desktop/gen/` 虽被 `.gitignore` 忽略，但 `build.rs` 调 `tauri_build::build()`，tauri-build 2.8.1 每次构建都会 `fs::create_dir_all` 并重写 `gen/schemas`（`src/lib.rs:134/251`、`src/acl.rs:123/135/275`），全新 checkout 不会缺 schema；`icons/icon.ico`（47 KB）、`icon.png`、`capabilities/default.json`、`ui/*` 均已入库（`git ls-files` 确认），两个 Windows job 所需文件齐备。

### 新发现问题（均非阻断）

1. **（低，覆盖损失）Windows 的「无盘符根路径」分支不再有测试覆盖**：改前 `("abs", "/etc/passwd")` 在 Windows 上走 `Component::RootDir`（`must stay inside…`）；改后 Windows 只测 `C:/Windows/win.ini`（`is_absolute` 分支），`\foo` / `/foo` 这类 RootDir-only 路径没有断言了。行为仍被 `executor.rs:763-768` 拒绝，只是没钉住；若要补，可在 `cfg!(windows)` 下加一条 `("rooted", json!({"path": "/foo"}), "must stay inside the project directory")`。
2. **（低）`workflow_dispatch` 时 `TAG_NAME` 是分支名**：`${{ github.ref_name }}` 在 dispatch 下为 `main` → 产物 `MuseDesk-Tauri-main-win-x64.exe`。`publish-release` 有 `if: startsWith(github.ref, 'refs/tags/v')` 不会误发布；另外若 tag 含 `/`（`v*` 模式能匹配），`cp` 会写到 `release/<子目录>/…` 导致上传 glob 不命中（`if-no-files-found: error` 会明确报错，不静默）。
3. **（低，已在 VERIFICATION 记为未验证）ubuntu 上只加了 `--no-sandbox`**：GH 托管 runner 常见还需 `--disable-dev-shm-usage` 兜底（`/dev/shm` 偏小），`--headless=new` 需 Chrome ≥ 112（ubuntu-latest 当前预装满足）；只能在远端 runner 实测。
4. **（极低）`Swatinem/rust-cache@v2` 的 `workspaces: rust`**：`rust-tests`（core+runtime）与 `desktop-build`（desktop+tauri）共用同一 workspace 键，会互相 restore `rust/target`，只影响命中率与磁盘，不影响正确性。
5. **（极低，文档）`rust/README.md` CI 段**写的「ubuntu-24.04 blocks the Chromium userns sandbox」与 `ui_smoke.mjs` 注释一致、当前 `ubuntu-latest` 确为 24.04；镜像升级后版本号会过时，无功能影响。
6. **（极低）`build-tauri-windows` 无 `timeout-minutes`**：`lto = true` + `opt-level = "s"` 的 release 构建在 windows-latest 上可能 10 分钟级，GH 默认 6 小时够用，仅提示。

（两个 workflow 均未在 GitHub Actions 远端实跑，`rust-ci.yml` 无本地 YAML 解析器，按行人工核对；本轮未发现语法/缩进问题。）

## § rev10 — P7.1（input_file 端口 + inspector 控件）复审

**结论：PASS**（无阻断问题；下面 7 条非阻断观察）

### 实测（本轮独立复跑）

- `cd rust && cargo test --offline -p musedesk-core -p musedesk-runtime --config 'source.tuna.registry="sparse+https://mirrors.tuna.tsinghua.edu.cn/crates.io-index/"'` → **EXIT=0**
  - `graph_flow 26 / p2_parity 23 / p3_flow 13 / p5_graph_edit 4 / p6_pool 22 / p7_kinds 9 / runtime_flow 10`，合计 **107**（与 claims 一致）
  - 日志唯一警告是 `warning: C:/Users/sfkj/.cargo/config is deprecated in favor of config.toml`；**没有** unused / non-camel-case 之类的 `PortType` 相关警告
- 仓库根 `node rust/scripts/ui_smoke.mjs` → **`124 passed, 0 failed, 124 total`**（EXIT=0，与 claims 一致）
- `cargo build -p musedesk-desktop` 本轮**未复跑**（约 6 分钟，不在本轮要求清单里），沿用 VERIFICATION 记录，未独立验证

### git diff 静态核对

- **domain.rs**：`PortType` 现为 `Text / Json / Any`（不 derive `Serialize`，只经 `as_str` 进 catalog，端口类型不落盘）；全仓 grep `PortType::File`、`"file"` 均无残留（`app.js:363` 的 `input_file: "file"` 是 `NODE_ID_BASE` 节点 id 前缀，与端口类型无关）；14 种节点无 `file` 端口。`Text` 比 `File` 严格更宽（`File` 原先只匹配 `Any`），不存在「存量图被新校验拒绝」的问题。执行器 `InputFile` 产出 `{ out: text, path, bytes }`（`executor.rs:660-679`），与 `Text` 对齐。
- **index.html**：5 个行块 + 6 个控件 id（`ins-path` / `ins-judge` / `ins-template` / `ins-max-items` / `ins-sub-project` / `ins-cron`）全部存在且与 app.js 的 `$()` 一一对应；隐藏靠 `style.css:1168` 的 `.wb-inspector .hidden { display: none; }`，能覆盖新增的 `<div class="hidden">` 行。
- **app.js**：`setCfgField` 空串 / null / undefined 删键、`0` / `false` 保留（`delete cfg[key]` 路径正确）；`readConfigArea` 解析失败返回 `{}`（见非阻断 1）；5 个行切换在 `insFor` 早退**之后**（与既有 bot 行一致），节点 kind 不能在原地修改，切换选择时 `insFor` 置 null 并重填，故不会残留错 kind 的行与旧值；6 个监听绑定的元素均为静态 HTML 节点，脚本加载时一定存在；`memberBotIdsOf` 追加 `merge_judge.judgeBotId`，去重/顺序与 P5 既有断言 `["bot-2","bot-1"]` 一致。
- **graph_flow.rs**：新测试有鉴别力（`validate` 通过 + `port_type == Some(Text)` + `input_file → merge_concat.candidates` 仍 `PortTypeMismatch` + 全 catalog 无 `"file"`）；旧异型用例改成 `input_file → merge_concat.candidates` 后仍是真实的类型不匹配。
- **ui_smoke.mjs**：新增断言实数 **21** 条（逐条数过），每条都从控件操作断言到 config JSON 再断言到落盘后的 graph config，不是只断言「元素存在」。

### 对照抽查（2 个 CF 独立复跑 + 还原）

| 项 | 实测 |
|---|---|
| 基线 sha256 | `domain.rs` = `d7522138785b80080a01918c4a7e54f36a01f41a2ab199f4a704da657b99286e`、`app.js` = `a79b1690ee9f5cc9f8d94c2c9d01728a7d3a325ad25f51fca17ffc9b690c9497`（与 VERIFICATION 记的 `d7522138…` / `a79b1690…` 前缀一致） |
| **CF-A** | 备份 `cp domain.rs /tmp/rev10_domain.bak` → `sed` 把 `InputFile => (&[], &[("out", Text)])` 改成 `("out", Json)` → `cargo test --offline -p musedesk-core --test graph_flow`：**`FAILED. 24 passed; 2 failed`** —— `input_file_out_is_text_and_feeds_bot_chat_and_transform ... FAILED`，`panicked at crates\musedesk-core\tests\graph_flow.rs:918:18`（`validate(&g).unwrap()`）；同时 `validation_rejects_cycles_and_bad_ports ... FAILED`，`panicked at graph_flow.rs:499:5`（新的 mismatch 用例依赖 `text → json` 不兼容）。还原 `cp` 回备份 → sha256 = `d7522138…`，**与改前逐字节一致** |
| **CF-C** | 备份 `cp app.js /tmp/rev10_app.bak` → 删掉 `memberBotIdsOf` 里 `if (n.type === "merge_judge" && cfg.judgeBotId && !ids.includes(cfg.judgeBotId)) ids.push(cfg.judgeBotId);` → `node rust/scripts/ui_smoke.mjs`：**`FAIL P7.1: memberBotIds picks up the judge bot   [["bot-2"]]`**，`123 passed, 1 failed, 124 total`（与文档逐字一致）。还原 `cp` 回备份 → sha256 = `a79b1690…`，**与改前逐字节一致** |
| 未复跑 | CF-B（judge 监听）与 CF-D（subgraph 排除自身）未复跑；二者与 CF-C 同属「控件 → 断言」链路，CF-C 已证明该链路有鉴别力 |
| 收尾 | `git status --short` 仍只有原 7 个未提交文件，`git diff --stat` 与复审开始时完全相同；本轮只改了 `REVIEW.md` |

### 文档核对

- `rust/README.md`：目录计数（`graph_flow.rs # 26 tests`、`ui_smoke.mjs … 124 assertions`）、P5 inspector 段补的 P7.1 字段、`memberBotIds` 说明（+ `merge_judge.judgeBotId`）、新增 `### P7.1` 节，逐项与代码/实测对得上；`124 assertions (52 new for P5, 21 for P7.1)` 的 21 实数一致。
- `VERIFICATION.md` 的 P7.1 节：交付物清单与 diff 一致；实测块 107 / 124 / 各 suite 计数逐项对上；CF 表 4 条的「回退内容 → 断言」对应关系成立；未验证/已知缺口列表与实际一致（`judgeBotId` 只写驼峰、`maxItems` 无上限、`path` 只 trim、未在真壳手点）。
- 小瑕疵（非阻断）：① VERIFICATION 的 CF-A 行只列了 `input_file_out_is_text_and_feeds_bot_chat_and_transform` 一个失败，实际还会带倒 `validation_rejects_cycles_and_bad_ports`（2 failed）；② README 没有一处写「当前总数 107」（P7 节仍是 `Total Rust tests: **106**`，P7.1 节只写 graph_flow +1 → 26 与 ui_smoke 103 → 124，107 需自己加）。

### 新发现问题（均非阻断）

1. **（低）`setCfgField` 在 `#ins-config` 是非法 JSON 时会吞掉整段 config**：`readConfigArea()` 的 `catch` 返回 `{}`，此时用户只要动任一类型化控件（path / judge / template / maxItems / subgraph / cron），`setCfgField` 就把 textarea 覆盖成「只剩这一个键」——用户正在手改的其余字段全丢且无提示。建议 `readConfigArea` 失败时返回 `null`，`setCfgField` 见 `null` 直接 return（或在 `#ins-error` 提示先修 JSON）。
2. **（低）`maxItems` 的 `parseInt` 仍吃数字前缀**：`parseInt("3abc")` → 3、`parseInt("2e3")` → 2、`parseInt("1.9")` → 1。`type="number"` 在 Chrome 里会把 `3abc` 清成 `""`，但 `2e3` 是合法数字字符串，会被静默截成 2。另外 `Math.max(1, n)` 只写 config 不回写输入框：框里是 `0` / `-3` 时 config 已写成 `1`，显示与配置不一致直到重新选节点。上限仍缺（VERIFICATION 已列为已知）。
3. **（低）`subgraph` 排除当前项目用的是 `wb.projectId`，而 `loadProjectData` 是异步的**：快速切换项目时 `wb.project`（渲染用的图）与 `wb.projectId`（下拉排除用）可能短暂错位，此时排除的是新项目而不是正在显示的项目。执行器有 `subgraph … cannot reference itself`（`executor.rs:924`）兜底；属既有竞态，非本轮引入。
4. **（极低）自引用 `config.projectId` 在下拉里显示为空**：若 `projectId` 已等于当前项目，它被 `continue` 排除，而「未知项目」占位分支也不触发（它仍在 `wb.projects` 里），`sel.value = cur` 落到不存在的 option → 下拉显示「（选择项目）」空值，textarea 里却仍留着自引用 id；用户以为没选，保存后还是自引用（由执行器报 config 错）。
5. **（低，覆盖性质）`ui_smoke` 的 `CATALOG` fixture 是手工镜像 Rust `node_catalog()`，无自动 parity 校验**：`P7.1: input_file out port is text (was file)` 实际校验的是「UI 把 catalog 的 `ty` 渲染进 `data-ty`」；若只回退 `domain.rs` 而忘了同步 fixture，ui_smoke 仍全绿（真正的护栏是 graph_flow 新测试）。同理 `loop_map` 的 `maxItems === "10"` 也来自 fixture。属既有结构，非本轮引入。
6. **（极低，语义外溢）judgeBotId 进 `memberBotIds` 会连带影响空 roster 的 `bot_pool`**：`bot_pool` 在 `config.botIds` 为空时回退到 `project.member_bot_ids`（`executor.rs:1038-1042`），所以带评审 Bot 的项目里「不填 botIds 的 bot_pool」现在会把评审 Bot 一起扇出。语义上说得通（评审 Bot 确是成员），但没有测试钉住；`run_judge` 本身不校验成员关系。
7. **（极低，既有）`renderInspector` 的 `insFor === node.id` 早退**会连同新行块一起跳过：图被后台改动（`refreshWorkbench` 重新拉项目）后，选中节点的新控件不会刷新到新 config，直到重新选节点或保存。既有模式，新字段沿用。

无阻断问题；`git status` 未多出文件，工作树未被本轮改动（除 `REVIEW.md`）。

## § rev11 — P8（取消 / subgraph 不落子项目盘 / merge_vote 归一 / 单遍模板）复审

**结论：PASS**（无阻断问题；下面 8 条非阻断发现 + 3 条文档 nit）

### 范围

未提交工作树 15 个文件（`git diff --stat`：+1074/-42）：`musedesk-core` 的 `graph.rs` / `domain.rs` / `store.rs`、`musedesk-runtime` 的 `executor.rs`、桌面壳 `bot_cmds.rs` / `main.rs`、UI `index.html` / `app.js` / `style.css`、三份 Rust 测试（`graph_flow.rs` / `p6_pool.rs` / `p7_kinds.rs`）、`ui_smoke.mjs`、`rust/README.md`、`VERIFICATION.md`。本轮只读源码，未改任何源码 / 测试 / 文档（除 `REVIEW.md` 两处）。

### 实测（本轮独立复跑）

- `cd rust && cargo build --offline --config 'source.tuna.registry="sparse+…"' -p musedesk-desktop` → `Finished dev profile [unoptimized + debuginfo] target(s) in 1m 07s`，**EXIT=0**（唯一 warning 是 `C:\Users\sfkj\.cargo\config` deprecated，与代码无关；无代码 warning）
- `cd rust && cargo test --offline --config 'source.tuna.registry="sparse+…"' -p musedesk-core -p musedesk-runtime` → **EXIT=0**
  - `graph_flow 29 / p2_parity 23 / p3_flow 13 / p5_graph_edit 4 / p6_pool 25 / p7_kinds 11 / runtime_flow 10`，合计 **115**（与 claims 一致：26→29、22→25、9→11、107→115）
- `node rust/scripts/ui_smoke.mjs` → **`133 passed, 0 failed, 133 total`**（EXIT=0，与 claims 一致；P8 新增 9 条 `PASS P8: …` 逐条列出）
- `sha256sum rust/crates/musedesk-runtime/src/executor.rs` = `05f6261082c32de54308f95dee067e3f33d4d6b2f880f93df9ce570a09add37c`，与 VERIFICATION 记的 `05f6261082c32de5…` 一致
- **未复跑** 4 条回退对照实验（需改源码后还原，本轮禁止改源码）；改为核对表中引用的行号：`p6_pool.rs:1496` = `assert_eq!(voted["count"], 3, …)`、`p6_pool.rs:1622` = `assert_eq!(exec.state.runs["in"].state, NodeState::Cancelled)`、`p7_kinds.rs:410` = `ProjectStatus::Idle` 断言、`p7_kinds.rs:503` = `snapshot("state.json") == state_before`、`p7_kinds.rs:841` = `out["a"] == "x{{in}}y"`，**5 处全部对得上**；按回退内容推演（trim 相等 → count=1；persist=true → 子项目 status 变 Completed / state.json 被覆盖；去掉 chain 检查点 → `in` 变 Done；链式 replace → `a = "xx{{in}}yy"`）均会在所引行 panic，对照表可信

### 逐项核对

**1. reducer（`graph.rs`）— 通过**
- `Cancel`（`graph.rs:619-650`）：`cancelled || completed || failed` 早退 → 幂等、不动已完成/已失败项目；否则 `cancelled=true`、`paused=false`，`Idle | Queued | Running | WaitingHuman` → `Cancelled`（`finished_at=now`），只 emit `project.cancelled` + `Notify{info}`，**不产生 `RunNode`**；`Done / Failed / Skipped` 保留。
- 终态守卫：`Start`（`:595` `st.started || st.cancelled`）、`Pause`（`:608` 增 `cancelled/completed/failed`，比改前更严）、`Resume`（`:653`）、`enqueue_ready`（`:443`）、`check_terminal`（`:531`）。`resolve_inputs` 把 `Cancelled` 上游当 `Skipped`（`:423`）。
- 迟到输入：`NodeCompleted / NodeCached / NodeFailed` 只在 `r.state == Running` 时生效，`HumanDecision` 只在 `WaitingHuman` 时生效；取消后节点已是 `Cancelled`，故全部忽略，且这三条路径末尾的 `enqueue_ready` / `check_terminal` 都被 `cancelled` 挡住。`Cancel` 后不存在任何能产出 `RunNode` 的分支（已逐 match 分支核对）。
- serde：`NodeState` 是 `rename_all = "snake_case"` → `"cancelled"`；`ProjectStatus` 是 `lowercase` → `"cancelled"`；`GraphState.cancelled` 带 `#[serde(default)]`（老 `state.json` 反序列化为 `false`）；`GraphInput::Cancel` 走 `tag = "kind", snake_case` → `{"kind":"cancel","now":…}`。`ui_smoke` 假后端的 `makeState` 也补了 `cancelled: false`，与 Rust 形状一致。

**2. 取消标志生命周期 — 主路径正确，但有一条泄漏路径（见发现 1）**
- 在途运行：`project_cancel`（`bot_cmds.rs:471`）先 `request_cancel` 写 `cancel.flag`，`is_running` 为真时**只**回读磁盘状态（`Executor::new` + `report_of` 全是读，无写），由在途执行器在 `chain` 的 `RunNode` 分支（`executor.rs:508`）与 `run_pool` 每个 worker 前（`:1174`）/循环后（`:1275`）的 `poll_cancel()` 消费；`poll_cancel` 先清 flag 再 `reduce_graph(Cancel)` 并直接写 `project.cancelled` 事件 + 通知；`advance` 收尾时 `state.cancelled` 再清一次（幂等），`sync_project` 落 `ProjectStatus::Cancelled`，`save_project/save_state/save_cache` 只在 `persist` 时写。`run_pool` 在 `poll_cancel` 命中后返回 `Err(config "cancelled by user")`，但 `run_node` 在 `:448` 见 `state.cancelled` 直接 `Ok(())`，**不会**产生 `node.failed`/重试/计费 —— 符合预期。
- 无在途运行（暂停 / 等待人工 / 空闲）：`is_running` 为假 → 走 `run_project_step(… exec.cancel(…)` → `clear_cancel` + `advance(Cancel)`。**暂停项目取消后状态确实变 `Cancelled`**（`paused=false`，节点 `Idle/Queued/Running/WaitingHuman` → `Cancelled`，`project.json` 落盘）；`graph_flow.rs` 的 `cancel_also_stops_a_paused_or_waiting_project` 在 reducer 层钉住了这一点（`executor.cancel` 只是 `advance` 的薄封装，路径同一条）。
- 无死锁：`running_projects()` 的 `Mutex` 只在 `enter/drop/is_running` 内短持锁，不跨 `.await`；`RunningGuard` 在 `run_project_step` 栈上，`?` 早退与 panic 都会 drop。
- **但**：flag 只在 `state.cancelled == true` 时被清。若取消发生在最后一个节点执行期间（节点内无检查点，如单 `bot_chat` 节点、或最后一个节点），该节点正常完成 → `completed=true` → `chain` 只剩 `EmitEvent` 没有 `RunNode` → `advance` 的 `if self.state.cancelled` 为假 → **flag 留在盘上**。详见发现 1。

**3. `persist = false`（`executor.rs`）— 指定的 5 类文件确实不再写，但 `cancel.flag` 仍是写路径（见发现 2）**
- 写路径逐条 grep：`save_project / save_state / save_cache` 全在 `if self.persist` 内（`:343-349`）；`record_event_bot` 在 `!persist` 时 `:1471-1475` 直接 `Ok(())`（不 `append_event`，也不递增 `event_writes`，R6 seam 不受影响）；`write_artifact` / `write_artifact_tagged` 的两处调用（`OutputFile` `:555`、`finalize_reply` `:1428`）都加了 `self.persist` 前置，对应的 `node.artifact` 事件也在同一分支内。其余 `self.store.*` 调用只有只读的 `load_project` / `read_events` / `load_cache` / `project_dir` 与 `cancel.flag` 的三个方法。
- `subgraph` 仍返回子项目 sink 输出（`:1047-1077`）并把 `child.state.dispatches` 以 `Fanout` 记到父预算（`:1024-1035`），父日志多一条 `node.subgraph`（`:1012`，子执行器 `record_event` 为空操作，不会写子日志）；`p7_kinds` 两个测试（`dispatches == 5`、子目录 5 个文件逐字节不变）与实测都通过。

**4. `normalize_vote` / `fill_template` — 通过（仅边界 nitpick）**
- `normalize_vote`（`:1554`）：全角 U+FF01..U+FF5E 折半角（含全角大写字母 / 数字 / 标点）、U+3000 → 空格、ASCII 标点与列出的 CJK 标点丢弃、空白折叠且不产生首尾空格（`pending_space = !out.is_empty()`，且标点被丢弃时 `pending_space` 保留，`"用 Rust 写！"` 不会多出尾空格）、逐字符 `to_lowercase` 支持多字符小写展开。空串 → `""`，不 panic；`picked` 非空保证 `tally[0]` 存在；平票首见胜（`>` 严格大于）；`winner` / `tally[].text` 取首见原文 trim，`tally[]` 增 `key`。
- `fill_template`（`:1523`）：单遍、按字符（`len_utf8`）推进，unicode 安全；`{{in_json}}` / `{{in_str}}` / `{{in}}` 因闭括号而不存在前缀歧义（`"{{in_json}}"` 不以 `"{{in}}"` 开头）；替换值不回扫。空模板返回 `""`。**唯一风险**是 token 为空串会死循环，当前两处调用都是字面量常量，暂无触发路径（见发现 5）。

**5. 桌面壳 / UI — 编译通过，行为自洽（两条小瑕疵见发现 3、7）**
- `bot_cmds.rs`：`running_projects` + `RunningGuard`（`:46-76`）在 `run_project_step` 进入即登记（`:403`），`spawn_blocking` 的 `await` 返回后释放；`project_cancel` 在 `is_running` 时不做任何写盘（只 `proj_load` / `bots_list` / `Executor::new` / `report_of`，全是读）；`main.rs:472` 已注册。
- UI：`#wb-cancel` 存在（`index.html:133`），`cancelBtn.disabled = st !== "running" && st !== "paused"`（`app.js:844`，刻意不看 `wb.busy`）；处理器（`app.js:1266`）直接 `invoke("project_cancel")`，绕开 `runStep` 的 busy 早退，仅在 `!wb.busy` 时采纳返回 report，否则交给在途 `runStep` 的 promise 落地；`state-cancelled` 类名与 `style.css:669/671` 对应（`ui_smoke` 断言了计算后的 `rgb(230, 226, 234)`）。`project_cancel` 在 UI 里只对 running/paused 可点，与后端语义一致。

**6. 测试 / 文档数字 — 全部对上**
- 新增测试有鉴别力：`cancel_stops_every_unsettled_node_and_is_terminal` 断言了 `finished_at`、无 `RunNode`、迟到 `NodeCompleted` 空 cmds、`Start/Resume/Pause/Cancel` 二次输入空 cmds；`cancel_flag_stops_a_pool_between_workers` 断言 runner 只被调 1 次、`dispatches == 4`、flag 被消费、事件里 `node.pool_worker` 只 1 条、后续 `resume/start/pause` 不再追加事件；`subgraph_does_not_overwrite_the_child_projects_saved_state` 逐字节比对 5 个文件/目录；`transform_and_loop_map_substitute_in_one_pass` 钉住二次展开回归。
- `VERIFICATION.md` P8 节：交付物逐项与 diff 一致；115 / 133 / 各 suite 计数与实测一致；对照表行号与断言对应（见上）；已知缺口（真壳未手点、节点内无检查点、`is_running` 与 `RunningGuard::enter` 之间的窗口、老 `state.json` 兼容、归一化的取舍）诚实且与代码相符。
- `rust/README.md` P8 节与实现一致；目录计数 29 / 25 / 11 / 133、`Total Rust tests: 115`、`project_cancel` 命令列表、`### Next` 改写均正确。

### 新发现问题（均非阻断）

1. **（中）`cancel.flag` 在「节点内无后续检查点就正常结束」时不会被消费，残留 flag 会取消下一次运行。** `advance` 只在 `self.state.cancelled` 时 `clear_cancel`（`executor.rs:339-342`）；`poll_cancel` 只在 `chain` 的 `RunNode` 分支（`:508`）与 `run_pool`（`:1174` / `:1275`）被调用。场景：单 `bot_chat` 节点（或任何最后一个节点）在回复等待期间被取消 → flag 写入 → 节点正常返回 → `NodeCompleted` → `check_terminal` 置 `completed=true` → `chain` 队列只剩 `EmitEvent(project.completed)`，不再有 `RunNode` → `advance` 的 `if self.state.cancelled` 为假 → **flag 留在 `projects/<id>/cancel.flag`**，此时 `is_running` 已为假、项目 `Completed`、UI 的取消按钮禁用，用户没有任何途径清掉它。后果：用户随后编辑图（`projects.rs:223` 删 `state.json`、状态回 `Idle`）再点「开始」→ 新 `Executor` 在第一个 `RunNode` 前 `poll_cancel()` 命中残留 flag → **未派发任何节点就变成 `Cancelled`**（`cancel_flag_before_start_dispatches_nothing` 正好证明这条路径存在）。自愈一次（该次取消会清掉 flag），但会白丢一次运行、且报错文案 `N node(s) stopped` 令人困惑。建议：在 `advance` 收尾无条件 `clear_cancel`（或在 `state.completed || state.failed` 时同样清），`Executor::cancel` 的 `clear_cancel` 可保留；现有 `cancel_flag_before_start_dispatches_nothing` 仍成立（它测的是「start 前 flag 存在」，不依赖「完成时不清 flag」）。（静态分析，未改码复现。）

2. **（中低）嵌套执行器（`persist = false`）仍会读并删除子项目的 `cancel.flag`。** `poll_cancel`（`executor.rs:361-364`）与 `advance`（`:341`）都直接对 `self.project.id` 调 `store.cancel_requested` / `clear_cancel`，嵌套子执行器同样走这两个方法。于是：① 与「nested 不碰子项目目录」的表述不完全一致（至少会 `remove_file` 子目录的 `cancel.flag`）；② 若用户恰好在子项目自己的一次运行里请求过取消、父项目此时把该子项目当 subgraph 跑，子项目的取消请求会被父的嵌套执行器吞掉并删掉 flag；③ 子执行器因此被置 `cancelled` 后，`run_subgraph`（`:1042-1045`）走的是 `did not complete (paused / waiting for a human decision)` 这条 **config 错（不重试）**，文案与真实原因（被取消）不符。建议：`poll_cancel` / `advance` 的 `clear_cancel` 加 `if self.persist`（或嵌套执行器不轮询取消），并在 `run_subgraph` 增加 `if child.state.cancelled { return Err(NodeFail::config(format!("subgraph {node_id}: project {pid} cancelled …"))) }`。

3. **（低）在节点内命中取消后，`chain` 仍会把队列里剩余的命令跑完，可能把 `node.dispatched` 写在 `project.cancelled` 之后。** `run_pool` 的 `poll_cancel` 命中后返回 `Err`，`run_node`（`:448-450`）返回 `Ok(())`，但 `chain` 的 `while` 循环（`:490-515`）继续 `pop_front`：`enqueue_ready` 一次可能压入多个 ready 节点的 `[EmitEvent(node.dispatched), RunNode]`，于是兄弟节点的 `EmitEvent(node.dispatched)` 会在 `project.cancelled` 之后落盘（该节点随后才在 `poll_cancel` 时被标 `Cancelled`），事件顺序变成 `project.cancelled → node.dispatched`。建议 `chain` 在 `run_node` 返回后检查 `self.state.cancelled` 直接 `return Ok(())`。

4. **（低）`run_subgraph` 在子项目被取消时错误文案误导**（同发现 2 ③）：`executor.rs:1042-1045` 把 `cancelled` 归到 `paused / waiting for a human decision`，且是 `NodeFail::config`（不重试）。补一条 `cancelled` 分支即可。

5. **（低）`fill_template` 对空 token 会死循环**（`executor.rs:1523-1540`）：若 `tokens` 里出现 `""`，`rest.starts_with("")` 恒真、`rest = &rest[0..]` 不推进。当前两处调用（`:717`、`:803`）都是字面量常量，暂无触发路径；建议 `debug_assert!(!tok.is_empty())` 或 `find(|(tok, _)| !tok.is_empty() && rest.starts_with(tok))`。

6. **（低，观察）`normalize_vote` 的两个边界**：① 只由标点/空白组成的候选归一到空 key `""`，彼此会合并成一票（`"！"` 与 `"?"` 同桶，`tally[].key` 为 `""`）；② CJK 标点表缺 `「」『』〈〉〔〕`，`「方案A」` 与 `方案A` 不同桶；③ 去标点会把 `1.2` / `12`、`a-b` / `ab` 合并（VERIFICATION 已写 `1,000`/`1000`、`don't`/`dont`，可一并补进已知缺口）。

7. **（低）UI：start 前被取消的项目，`#wb-start` 仍是可点的死按钮。** `app.js:839-840` 的 `notStarted = !gs || !gs.started` 在「从未启动就被取消」时为真 → `start.disabled = false`；点击后 `project_start` → reducer `Start` 因 `st.cancelled` 直接早退（`graph.rs:595`），界面无变化。建议 `start.disabled = wb.busy || !notStarted || st === "cancelled"`（或 `gs && gs.cancelled`）。`ui_smoke` 只在 running/paused 场景测了按钮态，覆盖不到这条。

8. **（极低）`RunningGuard` 的两个窄口子**（`bot_cmds.rs:58-76`、`:403-420`）：① `running_projects()` 若被 poison（某次 `project_cancel` panic），`enter` / `is_running` 的 `if let Ok` 静默跳过，`is_running` 变 `false` → `project_cancel` 会建第二个 `Executor` 并发写 `state.json`；② `guard` 在 async 任务栈上而非 `spawn_blocking` 闭包内，若该 future 被取消/drop 而阻塞线程仍在跑，guard 会提前释放。两者都窄，记录备查。

### 文档 nit（请顺手改）

1. **`rust/README.md:331` 是改前描述，与 P8 行为矛盾**：`merge_vote` — `tallies trimmed bodies … { out: { winner, count, total, tally } }`。现在是归一化 key 计数、`tally[]` 多了 `key` 字段；建议改成「tallies normalised bodies（见 P8）/ `{ out: { winner, count, total, tally: [{ text, key, count }] } }`」或在句尾加「（P8 起改为归一化计数，见下）」。
2. **`rust/README.md:393-395`（P7 `subgraph` 段）**：`a child that is not Completed (paused / waiting for a human decision) is a config error …` —— P8 后「被取消」也会落到这条，建议把 `cancelled` 一并写进括号（若采纳发现 4 改文案则同步）。
3. **`VERIFICATION.md` P8「未验证 / 已知缺口」**：建议补两条——「取消落在最后一个节点且该节点正常完成时 `cancel.flag` 不会被清（发现 1）」与「嵌套执行器仍会读/删子项目 `cancel.flag`（发现 2）」，或先修代码再写「已修」。

无阻断问题；本轮未改任何源码 / 测试 / 文档（除 `REVIEW.md` 首行与本节），`git status --short` 与复审开始时一致（15 个未提交文件）。

## § rev12 — P8.1（真壳端到端验证 + 阻塞步期间 #wb-cancel 禁用修复）复审

**结论：PASS**（无阻断问题；下面 5 条非阻断发现 + 3 条文档 nit）

### 范围

未提交工作树 4 个文件（`git diff --stat`：+160/-8）：`rust/apps/desktop/ui/app.js`（`renderProject()` 里 `#wb-cancel` 禁用表达式 + 注释，共 2 处行改动）、`rust/scripts/ui_smoke.mjs`（+8 行 = 2 条断言）、`rust/README.md`（P8 bullet 改写 / 新增 `### P8.1` / `### Next` 改写）、`VERIFICATION.md`（末尾追加「真壳端到端验证」节，+108 行）。`git status --short` 确认 `main.rs` / `theater_cmds.rs` 未被修改，grep 无 `MUSEDESK_TEST_SHARED_UDF` / 诊断 `eprintln` 残留。本轮只读源码与真壳产物，只改 `REVIEW.md`。

### 实测（本轮独立复跑）

- 仓库根 `node rust/scripts/ui_smoke.mjs` → **`135 passed, 0 failed, 135 total`**（EXIT=0，与 claims 一致）；新增两条断言实测输出：
  - `PASS P8: cancel enabled while a step is in flight on an idle project`
  - `PASS P8: start disabled while the step is in flight`
  - 其后的既有 P8 断言（running / cancel 调用 / 3 张 cancelled 卡 / 结算卡保持 done / badge 颜色 / 终态四按钮禁用 / status 行）全部仍 PASS，证明新块未污染后续状态。
- **未复跑**：`cargo build` / 真壳启动（按任务约束不启动 exe、不改其他文件、不做 app.js 回退实验）；改为静态推演旧表达式的鉴别力 + 直接读取真壳落盘产物核对文档。
- 真壳产物核对（`%APPDATA%/com.musedesk.rust/workspace/projects/` 下 5 个目录，全部实际存在）：
  - `proj-1a287d1a105-1`（single）：`status=completed`、`dispatches=3`、runs `in/bot/out = done(a1)`、`events.jsonl` **10** 行（顺序与 VERIFICATION 一致）、artifacts `bot-1.md` + `out-1.md`、`state.runs.bot.output.raw` = `[A] echo:… #3`。
  - `proj-1a287d1d3b4-2`（pool）：`status=completed`、`dispatches=5`、`events.jsonl` **15** 行（含两条 `node.pool_worker`：先 `bot-1a287a847d3-0` 后 `bot-1a287a8483a-1`，均 `done (status=unknown, 72 chars)`）、artifacts 3 个、`out-1.md` 为 `{count:1, tally:[key A, key B], total:2, winner: 首见 A 原文}`（两条 key 不同、各 count 1，winner 取首见原文）。
  - `proj-1a287d14dc4-0`（cancel）：`status=cancelled`、`dispatches=3`、`state.cancelled=true`、runs `in done(a1) / pool cancelled(a1) / merge cancelled(a0) / out cancelled(a0)`、`events.jsonl` **7** 行（末条 `project.cancelled` text = `3 node(s) stopped`）、artifacts 仅 `pool-bot-1a287a847d3-0-1.md`（无 B）、全 projects 树 `find -name cancel.flag` 为空（flag 已消费）。
  - `proj-1a287d222c3-4`（父 subgraph）/ `proj-1a287d222ba-3`（子）：父 `completed`、`dispatches=5`、`events.jsonl` **10** 行（含 `node.subgraph sg "project proj-1a287d222ba-3: 2 dispatch(es), completed=true failed=false cancelled=false"`）、`out-1.md` = `{"msg":"hello world"}`、`sg` 节点 output = `{dispatches:2, out:{msg:"hello world"}, projectId:"proj-1a287d222ba-3"}`；子目录仅 `project.json`(918B, sha256 前缀 `bc91d14e3645d16`) + 空 `artifacts/`，无 `state.json` / `events.jsonl`，子 `status=idle` —— 与 VERIFICATION 快照 `{"artifacts/":"dir","project.json":"bc91d14e3645d16b:918"}` 一致。
  - 仓外 `verify-shell/events.jsonl`（9 行）可分离出本轮 4 次运行：single 仅 `tag=A`（ts 1797574992180）；pool `A 1797575005177 → B 1797575010730`（相隔 5553ms ≈ 5.55s）；cancel 仅 `tag=A`（1797574971975，无 B）；另有一对修复前对照 `A 1797574590448 → B 1797574599688`；prompt 含 `# 你的角色` / `# 项目背景` / `# 本次任务\n标题：…` / `# 输出契约`。
  - 环境旁证：`%LOCALAPPDATA%/com.musedesk.rust/EBWebView/DevToolsActivePort` 首行 `63788`、`accounts/<id>` 两目录、`bots.json` 两个 mock bot 的 id 均与 VERIFICATION 相符。

### 逐项核对

**1. 新表达式真值表（PASS）**
- `cancelBtn.disabled = !(wb.busy || st === "running" || st === "paused")`（`app.js:847`），与旧式 `st !== "running" && st !== "paused"` 在 `!wb.busy` 时逐项等价（De Morgan，`idle/completed/cancelled/failed` 均 disabled=true，`running/paused` 均 false），行为不变。
- `wb.busy=true`：`st=idle` → enabled（本轮修复目标，阻塞 `project_start` 全程可点）；`st=running` → enabled；`st=paused` → enabled（阻塞 `project_resume` 期间可取消）。三者正确。
- `wb.busy=true` 且 `st∈{completed,cancelled,failed}` → 也 enabled，数学上略宽；但 UI 上 `start` 需 `notStarted && st!=="cancelled"`、`runStep` 只由 start/pause/resume 与 gate 卡触发，这种组合实际不可达（`renderProject` 每次重算时 `!wb.busy` 会立即纠正），且后端 `project_cancel` 对终态幂等并会先清 flag（`Executor::cancel` → `clear_cancel` + reducer 早退）。见非阻断 1。
- `wb.project == null` 分支（`app.js:808-820`）四个按钮统一 `disabled = true`，busy 不影响该分支；`$("wb-busy")` 的两处 toggle 在互斥分支，无重复副作用。

**2. 其余按钮 / 状态（PASS，另有 3 条既有小问题）**
- `start/pause/resume`（`:841-843`）都含 `wb.busy ||` 项，busy 期间一律禁用，与新旧 `st` 组合无关，正确；`#wb-pause` / `#wb-resume` 在阻塞步期间同样不可点。
- 全仓 grep `cancelBtn.disabled` / `wb-cancel`：只有 `app.js:811`（无 project 全禁）与 `app.js:847` + `index.html:133` 初始 `disabled`，无第二处重复计算。
- `#wb-cancel` handler（`:1269-1285`）：`if (!wb.busy && report && report.project)` —— busy 时跳过采纳是正确的（在途 `runStep` 的 promise 落地会 `loadProjectData + renderProjects + renderProject`），且后端两条分支（`is_running` 只读、否则 `run_project_step`）都返回 `report_of` 的非 null report，不存在 `report.project` 解引用 null。busy 时点击后后端 `emit_report` 还会触发 `project-changed` listener（`:1387-1395`）重拉磁盘并重渲染，此时 `wb.busy` 仍 true → 取消按钮仍可点。
- 双击取消：① 两次都在途 → 两次 `is_running=true`，只各写一次 flag、只读回报，在途执行器消费一次 flag，无害；② 第二次落到步已结束后 → `is_running=false` 走 `exec.cancel`：先 `clear_cancel` 再 `advance(Cancel)`，对已 `cancelled` 项目幂等、对已 `completed` 项目被 reducer 终态守卫放过，不会误改状态、不留 flag。唯一理论问题是两次并发 `request_cancel` 的 `atomic_write` 共用同一临时文件名（见非阻断 2）。
- 受 `busy + st` 影响但仍存在的其它项：gate 卡片「批准/驳回」按钮未按 `wb.busy` 禁用（点击被 `runStep` 早退静默吞掉，见非阻断 3）；`renderProjects` 列表 badge 与 `#wb-sub` 在阻塞步期间仍是步前 status（列表一直显示 `idle`，靠 `#wb-busy`「运行中…」提示，见非阻断 4）。

**3. ui_smoke 新增断言（PASS）**
- 鉴别力（静态推演，未改码）：旧式在 `st="idle"` 下 `("idle" !== "running") && ("idle" !== "paused") === true` → `cancelBtn.disabled === true` → `!$("wb-cancel").disabled` 必为 `false` → **第一条新断言必然 FAIL**，与 VERIFICATION 记的 `134 passed, 1 failed` 一致。第二条（`$("wb-start").disabled`）在旧式下也 true，属护栏断言（防有人从 `start.disabled` 删掉 `wb.busy`），无鉴别力但无害。
- 无状态污染：块在「项目刚创建并选中」后执行，`wb.busy = true; renderProject(); … wb.busy = false; renderProject();` 成对恢复；`renderProject()` 幂等（只重建卡片/读 localStorage 布局/重算按钮，不调 `invoke`）；恢复后 `start.disabled` 回到 false（`gs=null → notStarted=true`、`st=idle`），随后 `$("wb-start").click()` 仍能进入 `runStep` → fake `startProject` 置 running，后续 P8 断言全 PASS（本轮 135/0 实跑印证）。`wb.busy` 手动置位绕过了 `runStep`，测的是 `renderProject` 公式本身而非 runStep 路径，对 fake 同步后端可接受。
- `TEST_SRC = String.raw\`…\`` 内插入的 8 行为纯 JS + 单行 `//` 注释，**无反引号、无 `${`、无反斜杠**，不会破坏模板字符串。

**4. 真壳产物与文档数字（PASS）**
- `VERIFICATION.md` 新节：proj id ×4 + 子 id、single 10 条 / pool 15 条 / cancel 7 条 / subgraph 10 条 events、dispatches 3/5/3/5、节点状态与 attempt 数（cancel 的 `merge/out` 为 `a0`）、`project.cancelled "3 node(s) stopped"`、flag 消费、mock 只收到 A、pool 两 worker 5.55s、`merge_vote total=2 / 1:1 / 首见 A winner`、`node.subgraph` 文案、子目录 sha+字节数、子项目无 state/events，**逐项与磁盘一致**（见上节实测）。
- 「已排除的启动坑」表与 PowerShell Job / WebView2 / `--enable-logging --v=1` 的具体毫秒、端口、rect 属真壳运行时证据，本轮按约束未启动 exe 复现；但 `DevToolsActivePort=63788`、accounts/bots/projects 落盘均可旁证，且 `main.rs` / `theater_cmds.rs` 已无诊断残留。按记录采信。
- `rust/README.md`：P8 bullet 的新表达式与括号说明、`### P8.1` 四项结果与 133→135 / `134 passed, 1 failed` 回退描述、`### Next` 中「真壳覆盖仍限于本地 mock」条目替换，均与代码和实测一致；仅 `ui_smoke` 断言总数的两处旧计数未同步（见文档 nit 1）。

### 新发现问题（均非阻断）

1. **（极低）`busy=true` 且终态 status 时取消按钮也会可点**：`!(wb.busy || st === "running" || st === "paused")` 对 `wb.busy && st∈{completed,cancelled,failed}` 也给 `disabled=false`。正常 UI 路径不可达（端态后 start/pause/resume 全禁，gate 卡只在 waiting_human 时存在），且后端取消对终态幂等、先清 flag；仅作记录，若以后加「终态下也可发起阻塞动作」的入口，建议把终态并入禁用条件。
2. **（低，后端既有）双击取消触发两次并发 `project_cancel` 共用 `cancel.tmp<pid>`**：`Store::request_cancel` 走 `atomic_write`（`store.rs:227-234`），临时文件名固定为 `path.with_extension("cancel.tmp<pid>")`；UI 在 busy 期间不暂态禁用取消按钮，快速双击会在两三个命令线程上并发 `fs::write` + `fs::rename` 同一临时路径，Windows 上可能一次 `rename` 拿到 NotFound/访问冲突 → 前端 `alert(String(e))`。语义上幂等无害（最坏一次弹窗），建议临时名加原子计数/线程后缀，或 UI 点击后到 promise 落地前暂禁 `#wb-cancel`。
3. **（低，既有 UX）阻塞步期间 `waiting_human` 卡片的「批准/驳回」按钮仍可点**：`renderProject` 里 gate 按钮未按 `wb.busy` 置 `disabled`，点击走 `runStep` 在 `if (wb.busy) return;` 被静默吞掉，无任何反馈。与本次 `#wb-cancel` 修复同属「busy 态按钮」一族，建议 `ok.disabled = rej.disabled = wb.busy` 或 `disabled` 样式。
4. **（极低，既有显示）阻塞步期间列表 badge / `#wb-sub` 仍是步前 status**：`renderProjects` 的 `p.status` 与 `renderProject` 的 `#wb-sub` 都取 `wb.projects` / `wb.project` 的 `status`，`project_start` 在 `emit_report` 之前不会推新 status；取消时 `is_running` 分支 emit 的 report 也是步前盘面（`listener` 重渲染仍显示 `idle`），只有 `#wb-busy` 的「运行中…」在动。不影响逻辑，README/VERIFICATION 已说明阻塞命令语义，可不动。
5. **（极低，既有竞态被本次修复放大触达面）前端 `wb.busy=true` → 后端 `RunningGuard::enter` 之间的窗口**：此前 idle 起跑期间按钮是禁用的，现在一点开始即可立刻点取消，正好落进 `project_cancel` 读 `is_running=false` 的窗口时，会走第二个 `Executor` 的 `exec.cancel` 分支（可能把盘面 `idle` 写成 `cancelled` 后再被在途 `start` 加载）。窗口在 `spawn_blocking` 闭包首行之前，仍是毫秒级；rev11 发现 8② 与 VERIFICATION P8 已知缺口已记，非本轮引入，仅需知晓。

### 文档 nit

1. **`rust/README.md` 断言总数两处仍是旧值**：`:40` 目录树注释 `133 assertions`、`:254` `133 assertions (52 new for P5, 21 for P7.1 inspector fields, 9 for P8 cancel …)`。应更新为 **135**（并把 `9 for P8 cancel` 补成 `9 for P8 cancel + 2 for P8.1`）。
2. **`VERIFICATION.md:861` / `:901` 是 P8 当时交付物记录**：`disabled = st !== "running" && st !== "paused"` 与「桌面壳的取消只做了编译验证」作为历史记录本身可接受（与 P8.1 新节不冲突），但建议各加一句锚点——861 句尾加「（P8.1 修正为 `!(wb.busy || st === "running" || st === "paused")`，见下）」，901 加「（P8.1 已真壳手点验证，见下）」。
3. **取消点击时刻两处写法**：VERIFICATION 写 `1.26s`、README 写 `1.3s`——同一数取整，可不算矛盾；若求严可统一为 `~1.3s`。

无阻断问题；本轮未改任何源码 / 测试 / 文档（除 `REVIEW.md` 本节的追加），`git status --short` 与复审开始时一致（4 个未提交文件）。


## § rev13 — P8.2（真壳补跑：闸门 / 暂停继续 / 其余节点 / 分支 / 驳回）复审

**结论：PASS**（无阻断问题；1 条低危既有发现 + 1 条记录项 + 5 条文档 nit）

### 范围

未提交工作树 2 个文件（`git diff --stat`：`VERIFICATION.md` +34/-2、`rust/README.md` +28/-6，合计 +56/-6），`git status --short` 只有这两项；HEAD 仍是 `e8a8b5e`（P8.1）。源码 / 测试零改动：`rust/apps/desktop/ui/app.js`、`rust/scripts/ui_smoke.mjs`、`rust/crates/**`、`rust/apps/desktop/src/**` 均不在 diff 内。`VERIFICATION.md` 的改动 = 新增「### 第二轮：闸门 / 暂停继续 / 其余 5 种节点 / 分支未选中 / 驳回（同一构建 63788，未改源码）」小节（12 行表格 + 14 节点收口句）与改写「### 未验证 / 已知缺口（真壳后）」两条；`rust/README.md` = `### P8.1` 里插入 Second pass 段、`### Next` 真壳条目改写。本轮只读源码、真壳落盘产物与仓外 `verify-shell/`，只改 `REVIEW.md`。

### 实测（本轮独立复跑 / 读盘）

- `node rust/scripts/ui_smoke.mjs` → **`135 passed, 0 failed, 135 total`**（EXIT=0），与「本轮未改源码（`ui_smoke` 仍 135 passed）」一致。
- 按约束未跑 `cargo build/test`、未启停任何 exe；改为逐目录读盘 + 读仓外 mock 日志 + 源码推演。

**9 个真壳项目逐个读盘（`%APPDATA%/com.musedesk.rust/workspace/projects/`）**

| 项目 | 盘上事实（project.json / state.json / events.jsonl / artifacts） | 与文档 |
|---|---|---|
| `proj-1a287e44c57-5` gate | `completed`、`dispatches=3`、`completedAt=1797576216405`；runs `in=done(a1) / gate=done(a0) / bot=done(a1) / out=done(a1)`；events **14** 条 = `project.started` → `node.dispatched in` → `node.completed in` → `node.awaiting_human gate` → `project.paused` → `project.resumed` → `node.human_approved gate` → `node.dispatched bot` → `node.artifact bot` → `node.completed bot` → `node.dispatched out` → `node.artifact out` → `node.completed out` → `project.completed`；artifacts `bot-1.md` + `out-1.md`（各 124B，均为 `[A] echo:… #7`） | 一致 |
| `proj-1a287e49e85-6` input_file | `completed`、`dispatches=2`、`f=done(a1)` `output={bytes:32, path:"note.txt", out:"来自文件的文本\n第二行\n"}`；`out-1.md` 32B 与项目内 `note.txt` 逐字节相同 | 一致 |
| `proj-1a287e4a017-7` loop_map | `completed`、`dispatches=4`、`in/x/lm/out` 全 `done(a1)`；`x.output.out=["a","b","c"]`；`lm.inputs.list=["a","b","c"]`、`lm.output={count:2, out:["0:a","1:b"], truncated:true}`；`out-1.md` 13B = `["0:a","1:b"]` | 一致 |
| `proj-1a287e4a191-8` trigger_schedule | `completed`、`dispatches=2`、`t.output={cron:"*/5 * * * *", firedAt:1797576237634, out:"1797576237634"}`；`out-1.md` = `1797576237634` | 一致 |
| `proj-1a287e4a327-9` branch_if(true) | `completed`、`dispatches=3`、`br.output={true:"yes"}`；`out-1.md` = `yes` | 一致 |
| `proj-1a287e4a52f-a` merge_judge(`[B]`) | `completed`、`dispatches=5`；`mj.output={keywords:["[b]"], score:1, scores:[{A:0},{B:1}], out:<B 的回声>}`；`out-1.md` = `[B] echo:… #3`（B 的原文，不是 A）；artifacts 3 个（`out-1.md` + `pool-bot-…847d3-0-1.md` + `pool-bot-…8483a-1-1.md`） | 一致 |
| `proj-1a287e65efa-d` merge_concat | `completed`、`dispatches=5`；`mc.output={count:2, out:A+"\n\n"+B}`；`out-1.md` 251B 逐字节 = A 回声 + 空行 + B 回声 | 一致 |
| `proj-1a287e50bad-b` branch_if(false) | `completed`、`dispatches=2`、`br.output={false:"yes"}`、`out.state=skipped (attempt 0, output null)`；events 7 条含 `node.skipped out`；`artifacts/` 空目录 | 一致 |
| `proj-1a287e50c94-c` 闸门驳回 | `status=failed`、`failed=true`、`completedAt=null`；`gate=failed (a0, error:"驳回测试")`、`out=skipped`；events 7 条含 `node.human_rejected gate text="驳回测试"` / `node.skipped out` / `project.failed`；`artifacts/` 空 | 一致 |

**时间与环境旁证**：`%LOCALAPPDATA%/com.musedesk.rust/EBWebView/DevToolsActivePort` 首行 `63788`、文件 mtime 14:21（壳未重启），9 个项目目录 mtime 14:43–14:46 → 「同一构建、同一窗口补跑」成立。仓外 `verify-shell/events.jsonl` 14 行，第 10–14 行对应第二轮 5 次真实 webview turn：gate A `1797576216464`；merge_judge A `1797576238566` → B `1797576243308`（间隔 4742ms）；merge_concat A `1797576351579` → B `1797576356295`（间隔 4716ms）。单轮 ≈4.7s 与 `REPLY_POLL_MS=1500 × (首检 1 + 稳定 2)` ≈ 4.5s 加注入/取回开销吻合（bot_cmds.rs:251-256、303-325），故文档的「~4.7s」「9.7s（池 2 个 webview turn）」与日志自洽（项目内时间戳不能用来算耗时，见新发现 1）。

### 逐项核对

**1. 文档表格 12 行 × 磁盘（PASS）** — 上表 9 项逐字段命中，无一处不符：
- gate 行的 `events 4 / 5 / 6 / 14` 与 `node.awaiting_human`、`project.paused`、`project.resumed`、`node.human_approved` 全部对上；`gate(attempt0)` 与 `state.json` 一致；`out-1.md` + `bot-1.md` 与 `[A] echo:… #7` 一致。
- loop_map 的 `["0:a","1:b"]`（含 `truncated:true`）、merge_judge 取 B（`score 1 vs 0`）、merge_concat 的 `\n\n` 拼接、branch_if(false) 的 `out=skipped` 且项目 `completed`、驳回的 `error="驳回测试"` + `out skipped` + `failed`，逐字节 / 逐字段命中。
- 表格里的 UI 状态（卡片 批准×1 / 驳回×1、`pause` 可点 / `resume` 禁用 / `cancel` 可点 / `start` 禁用）按 `app.js` 推演一致：`start.disabled = wb.busy || !notStarted || st === "cancelled"`、`pause.disabled = wb.busy || st !== "running"`、`resume.disabled = wb.busy || st !== "paused"`、`cancelBtn.disabled = !(wb.busy || st === "running" || st === "paused")`（app.js:841-847），在 `st=running` 且 `gs.started=true` 下四值正是 `true / false / true / false`；gate 卡只在 `ns === "waiting_human"` 时渲染 1 个 `button.ok`「批准」+ 1 个「驳回」（app.js:900-918）。运行期 stdout 未入库（`verify-shell/` 只有脚本与 mock 事件日志），这部分按脚本输出采信。

**2. 「真壳两轮合计覆盖 14 种节点全部」（PASS，措辞见 nit 2）** — 对照 `musedesk-core/src/domain.rs:93-108` 的 `NodeKind::ALL` 14 项，逐项在真壳项目目录里找到 `state=done` 的实例：`input_text`(-5 `in`)、`input_file`(-6 `f`)、`bot_chat`(-5 `bot` / d1a105-1)、`bot_pool`(-a/-d/d1d3b4-2)、`merge_concat`(-d `mc`)、`merge_vote`(d1d3b4-2 `merge`，第一轮)、`merge_judge`(-a `mj`，criteria 路径)、`branch_if`(-9 true / -b false)、`loop_map`(-7 `lm`)、`human_gate`(-5 approve done / -c reject failed)、`transform`(-7 `x`)、`output_file`(多项)、`trigger_schedule`(-8 `t`)、`subgraph`(d222c3-4 `sg`，第一轮)。**14/14 成立**；句子里已显式限定两处「除外」（`merge_judge.judgeBotId`、`subgraph` 多 sink），不算夸大。

**3. `merge_judge.judgeBotId` 未跑的原因（PASS）** — `parse_choice`（executor.rs:1656-1669）取正文里**第一段连续 ASCII 数字**，落在 `1..=n` 才接受；mock 回声 = `[<tag>] echo:<prompt 末 60 字（空白折叠）> #<seq>`（mock_muse.py 页面脚本 `short = t.replace(/\s+/g,' ').slice(-60)`），而 assemble_prompt 的末 60 字（events.jsonl 第 10–14 行原文）是「…` ```diff 代码块（unified diff）。`」不含数字，于是第一个数字就是 `#<seq>`；`seq` 是页面级 `add()` 计数（每轮 user + assistant 各 +1），实测已到 #3/#5/#7/#9/#11，>2 时 `parse_choice` → None → `merge_judge {id}: judge bot {bid} did not name a candidate number (1..=2)`（executor.rs:951-957，retryable）。文档与代码 + mock 格式一致；「需 mock 支持可控评审回复后才能稳定验证」也准确（seq 恰为 1 或 2 时会偶然通过）。

**4. `rust/README.md` Second pass 段与 `### Next` 改写（PASS，结构见 nit 3）** — 与 VERIFICATION 逐条对齐：gate + pause / resume / approve、reject、input_file、loop_map、trigger_schedule、branch_if 两分支、merge_judge（1 hit vs 0、5 dispatches、~9.7s）、merge_concat；「Not exercised」三条（驳回按钮走 `window.prompt`、`judgeBotId`、阻塞步中暂停因 UI 禁 pause）与缺口列表一一对应，且与 `app.js:915` 的 `window.prompt`、`project_pause` 无 `is_running` 守卫（bot_cmds.rs:445-450，只有 `project_cancel` 在 :483 查 `is_running`）相符。**没有把没跑过的说成跑过。**

**5. 缺口列表新增两条的技术准确性（PASS）** — 「`project_pause` 没有 `is_running` 守卫」属实：`run_project_step` 只 `RunningGuard::enter`，`project_pause / resume / human_decision` 直通 `Executor::pause / resume / human_decision`，不查 `is_running`（bot_cmds.rs:395-418、445-464）；与 rev11 记的竞态同类。「UI 在 `wb.busy` 时禁用 pause」属实（app.js:842）。

### 新发现问题（非阻断）

1. **（低，既有）单次阻塞命令内所有时间戳被冻结在命令开始时刻**：`run_project_step` 只在进 `spawn_blocking` 后取一次 `now_ms()`（bot_cmds.rs:418 `step(&mut exec, &runner, now_ms())`），executor 每次 advance 复用 `self.now = input_now(&input)`（executor.rs:334），于是同一次 `project_start` 里 `node.dispatched / node.completed / project.completed` 的 `ts`、`runs[*].startedAt / finishedAt`、`project.completedAt` 全部相等且等于步开始时刻。盘上旁证：gate 项目 `completedAt=1797576216405`，而 mock 收到 bot A 请求是 `1797576216464`（晚 59ms，那一轮实跑 ~4.7s）；merge_judge 项目 `completedAt=1797576238549`，mock 的 B 请求在 `1797576243308`（晚 4.76s）；P8.1 的 pool 项目同样（`…005163` < mock A `…005177`）。后果：`events.jsonl` 算不出真实耗时，`trigger_schedule` 的 `now / firedAt` 是步开始时刻而非触发时刻。非本轮引入，也不影响本轮文档（4.7s / 9.7s 取自脚本 `Date.now()` 差，与 mock 日志吻合）；如在意可在 `step` 循环里逐步传 `now_ms()`。
2. **（极低，仅记录）`merge_judge` 的 criteria 判定是 lowercased 子串包含**（executor.rs:964 `lower.contains(k)`，关键词由 criteria 切分并 lowercase），无词边界；本轮 `criteria="[B]"` 命中 `[B] echo:` 正确，但同类短标记也会命中 `x[B]y`。既有设计（P7 起），非本轮改动。

### 文档 nit

1. **`VERIFICATION.md:1040` 的「见下」是悬空引用**：「（`merge_judge.judgeBotId` 路径与 `subgraph` 多 sink 除外，见下）」——下方缺口列表只有 `judgeBotId` 一条，全篇没有 `subgraph` 多 sink 的真壳缺口条目（「多 sink」只在 `:644` 的规格描述里出现）。要么补一条缺口（真壳只跑了单 sink 子图），要么把「见下」只挂在 `judgeBotId` 上。
2. **「`run6_kinds.mjs`（5 个纯执行器 kind）」措辞与事实不合**：run6 的 5 个 case 里 `merge_judge` 那一例带 `bot_pool`，mock 日志第 11/12 行证明真跑了两次 webview turn（间隔 4.74s）；表格自己那行也写了「池 2 个 webview turn」。建议改成「5 个 kind（其中 `merge_judge` 一例另带 `bot_pool` 两次 webview turn）」。
3. **`rust/README.md` 段落顺序**：Second pass 段（548-567）插在 P8.1 四条结果之后、而「The live run exposed one UI bug and it is fixed here …」（569-573，讲的是 P8.1 的 `#wb-cancel` 修复）之前，读起来像第二轮之后才修；另外这一节标题仍是 `### P8.1 — real-shell end-to-end`，P8.2 没有自己的小节标题 / 日期锚点。建议把 Second pass 段挪到修复段之后，或给它一个 `Second pass (P8.2)` 小标题。
4. **两份文档的「未跑」清单不对称**：VERIFICATION 的 14 节点句里列了 `subgraph` 多 sink，README 的 `### Next` 只列了「驳回按钮 / `judgeBotId` / 阻塞步中暂停 / 两账号并发」。配合 nit 1 一起改最省事。
5. **`human_gate` 不消耗 dispatch 未提**：文档写 `gate(attempt0)` 正确，但没提 `dispatches=3` 只由 `in + bot + out` 构成（gate 走 `AwaitHuman` 不计派发）。属既有计费口径，非必须补，仅作提示。

无阻断问题；本轮只改了 `REVIEW.md`（第一行 reviewed-by 注释 + 本节追加），未触碰任何源码 / 测试 / 其他文档；`git status --short` 与复审开始时一致（除 `REVIEW.md` 本节追加外，仍是 `VERIFICATION.md`、`rust/README.md` 两个未提交文件）。

## § rev14 — P8.3（阻塞步独占守卫 RunningGuard::try_enter）复审

**结论：PASS**（无阻断问题；1 条既有低危时序观察 + 2 条代码/测试 nit + 4 条文档 nit）

### 范围

未提交工作树 3 个文件（`git diff --numstat`：`VERIFICATION.md` +38/-4、`rust/README.md` +23/-8、`rust/apps/desktop/src/bot_cmds.rs` +72/-15）；`git status --short` 只有这三项；HEAD 仍是 `bedb70e`（P8.2）。`ui_smoke.mjs`、`crates/**`、`app.js`、`main.rs` 不在 diff 内（`project_start/resume/pause/cancel/human_decision` 早已全部注册在 `main.rs:469-473`）。改动 = `RunningGuard::enter` → `try_enter -> Option<Self>`（bot_cmds.rs:58-91）、`run_project_step` 闭包内 `let Some(_guard) = … else { return Err(STEP_BUSY…) }`（:426-433）、`project_cancel` 抽出 `disk_report` 闭包 + `Err(e) if e == STEP_BUSY` 回落（:502-525）、末尾 `#[cfg(test)] mod tests`（:528-551）；文档 = `VERIFICATION.md` 新增「### 第三轮（P8.3）…」小节（:1043-1071）+ 两条缺口 bullet 改写（:1081-1085、:1093-1097），`rust/README.md` 在 `### P8.1` 节插入 Third pass (P8.3) 段（:575-588）+ `### Next` 两条 bullet 改写（:607-618）。

### 本轮独立执行 / 读盘

- `node rust/scripts/ui_smoke.mjs` → **`135 passed, 0 failed, 135 total`**（EXIT=0），与文档「`ui_smoke` 仍 135 passed」一致。
- `cargo test -p musedesk-desktop` → **`running 1 test … running_guard_refuses_a_second_step_for_the_same_project ... ok`；`1 passed; 0 failed`**（编译 4m40s，test profile；未改任何源文件）。
- 只读盘：`%APPDATA%/com.musedesk.rust/workspace/projects/` 7 个项目目录 + `project.json / state.json / events.jsonl / artifacts`、`%LOCALAPPDATA%/com.musedesk.rust/EBWebView/DevToolsActivePort`、仓外 `verify-shell/events.jsonl`（mock 真 webview turn 日志）、`rust/target/debug/musedesk-desktop.exe` mtime（**15:03:37**，对应文档「构建 15:03」；`DevToolsActivePort` = **53306**、mtime 15:04:12 → 「修复后壳在 15:04 重启」成立；修复前项目 mtime 15:00:40–15:01:28 早于 15:03 的构建）。

**7 个真壳项目逐盘核对**

| 项目 | 盘上事实 | 与文档 |
|---|---|---|
| 修复前 `-1a287f3a6a8-e` 步中暂停 | `completed` / `dispatches=5` / `completedAt=1797577221881`；events **16** = …`node.dispatched`(pool) → **`project.paused`(ev5)** → `node.artifact/pool_worker ×2` → `node.completed` → merge → out → `project.completed`；mock 日志两条 A `1797577221931`、B `1797577231205` | 一致（「16 events」「`project.paused` 夹在两次 dispatch 之间」「A `…221931` / B `…231205`」逐值命中） |
| 修复前 `-1a287f467ab-10` pause 后 resume | `completed` / `dispatches=5`；events **31** 条（含 **2× `project.completed`**、`project.paused`+`project.resumed`、重复的 `node.dispatched/node.completed/node.artifact/node.pool_worker`）；mock 日志 4 条 `[A,A,B,B]`：`…271300 / …273031 / …280544 / …280766`（Δ 2071ms / 9471ms / 9792ms） | 事实一致；**条数文档写「30 条」，盘上 31 条**（见文档 nit 1） |
| 修复前 `-1a287f41ef8-f` 12 并发 pause ×3 | events 36 条全部 `project.paused`，`project.json` status `paused` / `dispatches=0`，`state.json` 全部 `idle` | 一致（36/36 确实落盘；无 `tmp<pid>` 冲突复现的说法也如实标了「窗口太小未复现、保留为理论风险」） |
| 修复后 `-1a287f7b4b1-1` 步中暂停 | `completed` / `dispatches=5`；events **15** 条、**无 `project.paused`**、1× `project.completed`；runs `in/pool/merge/out` 全 `done(a1)`；mock 2 条 A `…487626` → B `…496876` | 一致 |
| 修复后 `-1a287f75a92-0` pause+resume 被拒 | `completed` / `dispatches=5`；events **15** 条、无 `paused/resumed`、1× `project.completed`；mock 2 条 A `…465637` → B `…474460` | 一致 |
| 回归 `-1a287f80d62-2` run4_cancel | `status=cancelled` / `dispatches=3`；runs `in done(a1)`、`pool cancelled(a1)`、`merge/out cancelled(a0)`；events 7 条 = 前 6 + `project.cancelled`；`cancel.flag` **不存在**（被消费）；mock 只有 1 条 A（pool B 前停下） | 一致 |
| 回归 `-1a287f8438c-3` run5_gate | `completed` / `dispatches=3`；events **14** 条 = `… node.awaiting_human → project.paused → project.resumed → node.human_approved → bot → out → project.completed`；artifacts `bot-1.md` + `out-1.md`；runs `gate done(a0)` | 一致 |

### 逐项核对

**1. `try_enter` 原子性与 Drop（PASS）** — `try_enter` 在 `running_projects().lock()` 持有的同一作用域内做 `set.insert(...)` 并以其返回值决定 `None` / `Some`（bot_cmds.rs:73-81）：查与占在同一次加锁内完成，没有「先 `is_running` 再 `enter`」的窗口；失败分支 `return None` 前局部守卫 `set` 已被 drop（锁未泄出函数），失败路径不会留下半占用。poison 处理与 `is_running` / `Drop` 一致（`unwrap_or_else(|p| p.into_inner())`，bot_cmds.rs:54、76、88），锁内只有 `HashSet` 操作不会 panic，poison 只是兜底。`Drop` 按 `self.0` 移除（:84-91），且守卫绑定在 `spawn_blocking` 闭包体内（:431），`proj_load` / `bots_list` / `step` 任一 `?` 提前返回、或闭包 panic 展开，都会走 `Drop` 解锁；异步 future 被丢弃不影响在途阻塞步的占用（与原设计一致）。

**2. 会建 `Executor` 的入口是否遗漏（PASS）** — `grep Executor::new`：`apps/desktop/src/**` 只有两处 —— `run_project_step` 的 :436（守卫之后）与 `project_cancel` 的 `disk_report` :507。`disk_report` 里 `Executor::new` 只做 `load_state / read_events / load_cache`（executor.rs:158-181，全是读盘），随后 `report_of` 只读内存字段，**不调 `advance/chain/start/cancel`，不写 `state.json / events.jsonl / cache.json`**，故不是第二个写者（`store.clone()` 传入仅因 `Executor::new` 取值；`Clone` 只是路径拷贝）。`project_start / resume / pause / human_decision`（:448-484）与 `project_cancel` 的「无步在跑」分支（:515）全部经 `run_project_step`。`subgraph` 的 `Executor::nested` 在 runtime 内部 `persist=false`，不落子项目盘，不属于命令入口。无遗漏。

**3. `project_cancel` 回落分支（PASS，1 条 nit）** — `disk_report` 闭包按参数借用 `&AppHandle / &Store / &str`，不捕获外层变量，`emit_report(app, …)` + `Ok(report)`（:504-511）；`is_running` 快路径（:512-514）保留。`Err(e) if e == STEP_BUSY => disk_report(...)`（:523）只拦 `STEP_BUSY`，其余 `Err(e) => Err(e)`（:524）原样上抛，**不会吞别的错误**；`run_project_step` 的 `map_err(|e| e.to_string())??`（:442）让 `STEP_BUSY` 逐字透传，`String == &str` 可比较且与生产端共用同一 `const`（:60、:432）。`request_cancel` 在两次尝试之前已落 flag（:502），故两条路径都保证 flag 已写。语义正确。（字符串哨兵比类型化哨兵脆一点，见 nit 1。）

**4. 新单测有效性（PASS，1 条 nit）** — `cargo test -p musedesk-desktop` 独立复跑通过（1 passed，0.00s）。测试用 `proj-guard-test-a / -b` 两个不与真实项目冲突的 id；`#[cfg(test)] mod tests` 是本 crate 唯一 `#[test]`（`grep "#\[test\]" apps/desktop/src` 只命中 bot_cmds.rs:532），cargo 同进程多线程跑测试时没有第二个测试碰 `running_projects()`，故**不会因全局 static 互相污染**；断言中途 panic 也会经展开 `Drop` 清掉 `first` / `other`。覆盖了「第二次拒绝 / 别的项目不受影响 / Drop 后可再进」三点。小缺口：第二次 `try_enter` 返回 `None` 后没有立刻再断言 `is_running(id) == true`（若错误实现把已有占用删掉，现有断言仍会通过），见 nit 2。

**5. `STEP_BUSY` 到前端与 `wb.busy` 禁用逻辑（PASS）** — `runStep`（app.js:1058-1076）在 `try/catch` 里 `alert(String(e))`：Tauri 命令返回 `Result<_, String>` 时 `invoke` rejection 就是该字符串，弹窗显示「项目正在运行：等当前步骤结束后再试」，随后 `wb.busy = false` 并 `loadProjectData / renderProject` 刷新，UI 能自愈，可接受。按钮侧：`start.disabled = wb.busy || !notStarted || st==="cancelled"`、`pause.disabled = wb.busy || st!=="running"`、`resume.disabled = wb.busy || st!=="paused"`、`cancelBtn.disabled = !(wb.busy || st==="running" || st==="paused")`（app.js:841-847）——阻塞步期间 `wb.busy=true` 三键全禁，`#wb-cancel` 保留可点且 handler 绕过 `runStep`、`!wb.busy` 时才采纳回包（:1269-1284），与后端「阻塞步中 pause/resume 报 STEP_BUSY、cancel 走 flag」完全一致；节点卡上的「批准/驳回」按钮虽未单独 disabled，但走 `runStep` 且入口 `if (wb.busy) return`（:1059）兜底，不会触发。`project_cancel` 的 `disk_report` 在 `is_running` 时照旧 `emit("project-changed")`，对 `wb.busy=true` 的前端无副作用（`runStep` 返回早退、cancel handler 只在 `!wb.busy` 采纳）。

**6. 文档 vs 实测盘面（PASS，4 条 nit）** — 上表 7 项逐值命中（事件条数 / 事件顺序 / 状态 / dispatches / artifacts / mock ts / `cancel.flag` 消费 / exe 与 CDP 端口时间线）；「12 并发 ×3 轮 36/36 无 tmp 冲突」如实标为「窗口太小、未复现、保留为理论风险」，没有把未复现说成已排除；修复前后的判据（same project 同时有几个 Executor）在盘上与 mock 日志上都可复核：修复前 `-e` 有 `project.paused` 被覆盖、`-10` 有两份 `project.completed` 与 4 条 mock 发送，修复后两个项目各 15 events / 1 份 `project.completed` / 2 条 mock 发送。文档未把没跑过的说成跑过。可改的小处见文档 nit。

### 新发现问题（非阻断）

1. **（低，既有，非本轮引入）`project_cancel` 的最后一段窗口可能留下未被消费的 `cancel.flag`**：`Executor::advance` 在 `chain` 结束后于 :343 `clear_cancel`，再 `save_project / save_state / save_cache` 才返回并释放守卫。若 `request_cancel` 的 `atomic_write(cancel.flag)` 恰好落在这几毫秒内（`clear_cancel` 之后、闭包返回之前），flag 会留在盘上，本次步已无检查点可消费它；下一次对该项目的 `advance`（需图编辑清掉 `state.json` 才会真跑）会在第一个 `RunNode` 检查点 `poll_cancel` 立即自取消。这正是 `executor.rs:337-341` 注释里写到的「a leftover flag would cancel the next run (e.g. after a graph edit cleared state.json)」。P8.3 的 `STEP_BUSY` 回落假定「在途步会在下一个检查点处理」，对绝大多数时刻成立，唯独这个末端窗口例外；属既有窗口（原 `is_running` 快路径同样存在），不影响本轮结论，仅记录。若要收紧：`project_cancel` 在 `STEP_BUSY` 回落后（或任一路径）不改；更根本的是 `advance` 把 `clear_cancel` 挪到 `save_*` 之后或与守卫释放同序。

### 代码 / 测试 nit

1. **`STEP_BUSY` 用显示字符串当错误码比较**（bot_cmds.rs:60、523）：生产/消费共用同一 `const`，且 `proj_load / bots_list / step` 的错误不会逐字等于这句中文，实际安全；但把控制流转折绑在面向用户的文案上，日后改文案或做 i18n 容易漏改。可考虑 `enum StepError { Busy, Other(String) }` 或至少加注释「勿改文案/改则同步 `project_cancel` 匹配」。
2. **单测可再钉一条**（bot_cmds.rs:538-541）：第二次 `try_enter(id)` 返回 `None` 后补 `assert!(is_running(id))`，才能证明「失败的占用不破坏既有占用」；目前把 `assert!(!is_running(id))` 放在 `drop(first)` 之后，错误实现（`None` 分支误删）也能通过该断言。

### 文档 nit

1. **`VERIFICATION.md:1052` 的「（30 条）」与盘上不符**：`proj-1a287f467ab-10/events.jsonl` 实为 **31** 行（31 条事件），应为「31 条」。同句「实际跑了 10 次派发」是「两份完整链 × 5」的推算，可加「≈」或注明为推算（盘上 `dispatches=5` 是事实）。
2. **`rust/README.md:487-491` 的设计描述已过期**：仍写「`RunningGuard` entering/leaving in `run_project_step`」「when `is_running(project_id)` it **only** drops the flag … otherwise it runs `run_project_step`」，没有提 `try_enter` 的独占拒绝与 `STEP_BUSY` 回落。Third pass 段把行为讲对了，但这条架构 bullet 建议同步补一句（例如「steps are exclusive via `try_enter`；`project_cancel` 在 `is_running` 或 `STEP_BUSY` 时都只报盘上状态」）。
3. **`VERIFICATION.md:1049-1051` 修复前表里「pause 写入 `paused=true`、4 次 mock 发送、两份 `project.completed`」是把 `-e` 与 `-10` 两个项目的事实并到一句**（`-e` 只有 1 份 `project.completed`、2 次发送），读起来像单个项目；建议像表格那样各自归属，或句首写「两例合起来」。
4. **`rust/README.md:575` 的 Third pass 段与 `### P8.1` 标题的从属**：P8.2 的 rev13 nit 3 已提过没有独立小节标题，本轮 P8.3 也继续挂在 `### P8.1 / P8.2` 节里，可一并给 `Second/Third pass` 各自加一行小标题或把节标题改成 `### P8.1 / P8.2 / P8.3`。

无阻断问题；本轮只改了 `REVIEW.md`（第一行 reviewed-by 注释 + 本节追加），未触碰任何源码 / 测试 / `VERIFICATION.md` / `rust/README.md`；`git status --short` 与复审开始时一致（除 `REVIEW.md` 外仍是 `VERIFICATION.md`、`rust/README.md`、`rust/apps/desktop/src/bot_cmds.rs` 三个未提交文件）。

## § rev15 — P8.4（真壳 `merge_judge.judgeBotId`）复审

**结论：PASS**（无阻断问题；1 条文档事实偏差 + 3 条文档 nit）

### 范围

`git status --short` 只有 `M VERIFICATION.md`、`M rust/README.md`（`git diff HEAD --stat`：+37/-10）；HEAD 仍 `bff9215`（P8.3）；无源码 / 测试改动（`rust/crates/**`、`rust/apps/**` 不在 diff 内）；`REVIEW.md` 已随 P8.3 入库、复审开始时工作树干净。独立复跑 `node rust/scripts/ui_smoke.mjs` → **`135 passed, 0 failed, 135 total`**（EXIT=0），与文档「`ui_smoke` still 135」一致。

### 逐项核对（读盘 + 读码）

1. **盘面数据逐值核对（PASS）** — `%APPDATA%/com.musedesk.rust/workspace/projects/proj-1a28808fb78-0`：
   - `state.json`：`dispatches=5`、`completed=true`、`runs` 的 `in/judge/out/pool` 全 `done`、`judge.attempt=1`；`runs.judge.output` 与文档表逐字段一致（`choice:2`、`judge:"bot-1a28808fb6d-0"`、`keywords:[]`、`score:0`、`scores` 两项 `{botId, choice, score:0}`、`out` = `[B] echo:… #1`）。
   - `events.jsonl`：**16 行**，类型序列 = `project.started` → `node.dispatched(in)` → `node.completed(in)` → `node.dispatched(pool)` → `node.artifact` + `node.pool_worker`（A）→ `node.artifact` + `node.pool_worker`（B）→ `node.completed(pool)` → `node.dispatched(judge)` → `node.artifact(judge-1.md)` → `node.completed(judge)` → `node.dispatched(out)` → `node.artifact(out-1.md)` → `node.completed(out)` → `project.completed`；judge 仅 1 次 `node.dispatched`、无 `node.retrying`。
   - `artifacts/`：`judge-1.md` = 裸 `2`（1 字节）、`out-1.md` = B 的回声（与 `pool-bot-1a287a8483a-1-1.md` 同为 124 字节且内容相同）、`pool-bot-1a287a847d3-0-1.md` = A 的回声。
   - `project.json`：`memberBotIds = [bot-1a287a847d3-0, bot-1a287a8483a-1, bot-1a28808fb6d-0]`（含 J），`graph` 与文档一致（`merge_judge{criteria:"", judgeBotId: botJ}`）；`memberBotIdsOf` 确为 `rust/apps/desktop/ui/app.js:347` 的 P7.1 函数。
   - 真壳环境：`accounts.json` 第三账号 `mock-J`（`acct-1a2880a0000-2` → `http://127.0.0.1:8765/chat?tag=J`）；`bots.json` 的 `mock-bot-J`（`bot-1a28808fb6d-0`，`accountId` 同上，role `judge`，`enabled:true`）；`DevToolsActivePort` = **54049**、进程 `musedesk-desktop.exe` PID **464** 在跑——与文档「PID 464、CDP 54049」一致。
   - mock `verify-shell/events.jsonl` 最后 3 行：`A ts=1797578621197` → `B ts=1797578627138`（Δ5941ms）→ `J ts=1797578633127`（Δ5989ms），与「~5.9s、~6.0s」一致；J 的 prompt 全文含 `候选：` + 两行 `1. [bot-1a287a847d3-0] [A] echo:…` / `2. [bot-1a287a8483a-1] [B] echo:…` + `只回复入选候选的编号（1 到 2 之间的一个整数），不要解释。`，且无「评审标准：」行（`criteria` 空时 executor.rs:931-933 跳过），与文档一致。
2. **代码表述核对（PASS）** — `NodeKind::MergeJudge` 在 `judge_bot_id` 存在时进 `run_judge`（executor.rs:427-431）；judge 节点在 reducer 只发 1 次 `RunNode`（graph.rs:509 `dispatches += 1`），`run_judge` 自身不 `Fanout`，故「评审 Bot 计 1 次 dispatch」成立（`p7_kinds.rs:649` 也断言 `dispatches == 5`）。`run_judge` 用 `finalize_reply(node_id, None, attempt, out)`（:947-949），`finalize_reply` 把 `contract.raw` 写成 `judge-1.md`（:1444-1457），即「`judge-1.md` 存的是评审回复正文」。`scores` 每项 `hits = keys 在候选 text 小写中的出现次数`（:959-967），`score = scores[idx]["score"]`、`keywords = keys`（:972-973），`criteria` 为空 → `split_keywords("") = []` → `score=0`，与文档一致。`parse_choice`（:1656-1669）取首个 ASCII 数字串并要求 `1..=n`，`"2"` → 2。
3. **mock `?tag=J` 改动（PASS）** — `SCRIPTED = QS.get('reply') || (TAG === 'J' ? '2' : null)`：tag=A/B 时两者皆 null → 仍走 `[<tag>] echo:<last60> #<seq>`；盘上 A/B 的 artifact / state / 事件日志均为回声、仅 J 为 `2`，实证未影响 A/B；docstring 已同步（`?tag=J` 或 `?reply=<text>`）。

### 新发现问题（非阻断）

1. **（文档事实偏差）`VERIFICATION.md:1098-1099` 的「单候选 / 候选 >9 / 评审 Bot 被禁用的真壳路径都只在 `p7_kinds` 单测里覆盖」与代码库不符**：`p7_kinds.rs:610` 的 `judge_bot_picks_a_candidate_by_number` 只覆盖 (a) 回复 `"2"`、(b) `"选 1"`、(c) unknown judge bot `"ghost"`、(d) 不可解析 `"都不错"` 重试；全仓 `grep judgeBotId` 仅此一处测试，**没有**单候选（`parse_choice(body, 1)`）、候选 >9（`n >= 10`，如回复 `"10"`）、评审 Bot 被禁用（executor.rs:916-920）的用例，`parse_choice` 也无直接单测。建议改成「这三条路径**尚无单测覆盖**」，或补上用例；`rust/README.md:598-600` 的 `Still unit-only: … single-candidate / >9-candidate shapes` 同样应改为「未覆盖」（不可解析回复那条确实由 `p7_kinds.rs` (d) 单测覆盖）。

### 文档 nit

1. **`VERIFICATION.md:1088` 措辞不准确**：「`run_judge` 无论是否走 `judgeBotId` 都会按 `criteria` 算 `scores`」——`run_judge` 只在配置了 `judgeBotId` 时调用；不配置时走 `run_pure`（executor.rs:629-668），也按 `criteria` 算 `keywords / score / scores`，但 `scores` 项只有 `{botId, score}`、无 `choice` 字段。建议改为「两条 `merge_judge` 路径都按 `criteria` 算 `scores`，`run_judge` 额外给每项带 `choice`」。
2. **`VERIFICATION.md:1080` 的「18.18s」无法从盘上复核**：盘上所有事件/状态 `ts` 都是 `Executor` 启动时冻结的 `now = 1797578619874`（`rust/README.md` 已注明单步共用 `now_ms()`），完成时间不落盘；18.18s 取自 run12 控制台输出（与 mock ts 跨度 A→J ≈ 11.93s 不矛盾）。建议表里注一句「18.18s 取自 run12 输出；盘上 ts 冻结」。
3. **`VERIFICATION.md:1082` 的 `judge-1.md`（内容 `"2"`）**：文件实际是裸 `2`（1 字节、无引号无换行）；用 `"2"` 表示字符串可接受，怕误读可写「内容为文本 `2`」。

无阻断问题；本轮只改了 `REVIEW.md`（第一行 reviewed-by 注释 + 本节追加），未触碰任何源码 / 测试 / `VERIFICATION.md` / `rust/README.md`；`git status --short` 除新增的 `M REVIEW.md` 外与复审开始时一致（`M VERIFICATION.md`、`M rust/README.md`）。

## § rev16 — P8.5（同账号 webview turn 串行化 `account_turn_lock`）复审

**结论：PASS**（无阻断问题；5 条非阻断 nit：锁外路径文档/注释精度、单测健壮性、文档时间线与遗留调试项目、Rust 测试总数、锁表只增不删）

### 范围

HEAD 仍 `37a5584`（P8.4），工作树 `M VERIFICATION.md`、`M rust/README.md`、`M rust/apps/desktop/src/bot_cmds.rs`（`git diff --stat`：+108/-6）；无 runtime / core / 其他源码改动。本轮只读代码与盘面，只改 `REVIEW.md`。

独立复跑：
- `cargo test -p musedesk-desktop --offline --config 'source.tuna.registry="sparse+https://mirrors.tuna.tsinghua.edu.cn/crates.io-index/"'` → `running 2 tests`（`running_guard_refuses_a_second_step_for_the_same_project`、`account_turn_lock_serialises_one_account_and_keeps_others_parallel`）`ok`，**`2 passed; 0 failed`**（0.17s，EXIT=0），与文档一致。
- `node rust/scripts/ui_smoke.mjs` → **`135 passed, 0 failed, 135 total`**（EXIT=0），与文档一致。

### 逐项核对

**1. 锁实现与作用域（PASS）** — `account_turn_lock`（bot_cmds.rs:364-371）：`OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>>`；map 锁只在 `entry(...).or_insert_with(...).clone()` 期间持有（:367-370）就释放，等待 turn 锁时不占 map 锁。`WebviewRunner::run`（:388-392）：`let turn = account_turn_lock(&account_id);` 在前、`let _turn = turn.lock()…` 在后，`_turn` 借用 `turn` 且先于 `turn` drop，生命周期/借用合法（编译通过）；`_turn` 是具名绑定而非 `_`，仍持有到函数末尾。锁覆盖**整个 webview turn**：`block_on(run_prompt_in_webview(…))` 全程（`activate_window` + `wait_for_composer` + `inject_message` + 轮询到回复/超时）都在 guard 作用域内，期间阻塞线程上无 `.await`（`block_on` 自己驱动 future），用 std `Mutex` 恰当。`run_prompt_in_webview` 返回 `Err`/提前返回或 panic 展开，guard 随作用域 drop 释放；panic 导致的 poison 由 `unwrap_or_else(|poisoned| poisoned.into_inner())` 恢复（:367、:390），不会把该账号永久锁死（map 锁同理）。

**2. 死锁 / 重入检查（PASS）** — `WebviewRunner` 只在 `run_project_step` 的 `spawn_blocking` 闭包内构造一次（bot_cmds.rs:462）；`NodeRunner::run` 的三个调用点（executor.rs:438 单节点、:946 `run_judge`、:1203 `run_pool` 循环）都在同一阻塞线程上同步调用，**一次 `run` 返回后才会进下一次**（`bot_pool` 逐 worker 顺序、`merge_judge` 在候选完成后才调 `run_judge`）。`run_subgraph`（executor.rs:981-1019）在同一线程同步跑 child `Executor`，不产生「持 turn 锁时重入同账号 `run`」。多个 `project_start` 各自在独立 `spawn_blocking` 线程：同账号在 `turn.lock()` 上排队（阻塞的是 blocking-pool 线程，不占 async worker），异号各拿各的锁并行。锁序无环：`RunningGuard`（`running_projects` 的锁）在 `step` 之前获取、之后不再碰；turn 锁内只走 webview 与 `state.inner`，不获取 `running_projects`；`project_cancel` 不拿 turn 锁。

**3. 未拿锁的路径（PASS，1 条 nit）** — `broadcast_prompt`（theater_cmds.rs:238-292）、`handoff_conversation`（theater_cmds.rs:299+）以及原始 `theater_*` 命令（`theater_extract_reply` / `theater_wait_composer` / `theater_inject_message` / `theater_new_side_chat` / `theater_extract_conversation`，theater_cmds.rs:165-235）都不拿这把锁；VERIFICATION.md:1120-1121 与 rust/README.md:610-611 如实写了 `broadcast_prompt` / `handoff_conversation` 不拿锁，但未提 `theater_*` 原始命令，且 doc comment（bot_cmds.rs:359-360）的「a project plus a manual broadcast」例子读起来像锁已覆盖 broadcast 一侧。见 nit 1。

**4. 单测有效性（PASS，2 条 nit）** — id 用 `acct-turn-lock-a/b`，与既有 `proj-guard-test-a/b` 不冲突，本 crate 只有这两个 `#[test]`，无全局 static 互污。流程：主线程拿住 `first` 的 guard → 子线程拿同账号 `same` 锁并 `send` → 主线程断言 `recv_timeout(150ms)` 超时（证明同号排队）→ drop guard → 断言 2s 内收到（证明释放后可继续）→ join。主路径无假阳性（若锁退化为不互斥，子线程快速 send，`is_err` 断言会失败）；但 150ms 负断言没有同步屏障，线程启动慢时可能掩盖退化；最后一段异号断言见 nit 2。

**5. 盘面数据逐值核对（PASS）** — 12 个项目 `project.json` 全部 `status=completed / dispatches=3`，`state.json` 的 `runs={in,bot,out}` 全 `done(attempt=1)`；`project.json` 的 `graph` 经 `bots.json`（`bot-1a287a847d3-0`=mock-bot-A、`bot-1a287a8483a-1`=mock-bot-B）核对，P1/P3/P4/P5 绑 A，P2/P6 绑 B，`input_text` 文案与表一致：

| 阶段 | 项目 | 盘上事实 | 与文档 |
|---|---|---|---|
| 修复前 ① | `proj-1a288131155-10`(A) / `…1165-11`(B) | out-1.md `#9` / `#5`；mock `A ts=1797579280813` / `B ts=1797579280818`（Δ5ms） | 一致 |
| 修复前 ② | `proj-1a288132b1b-12`(P3) / `…32b26-13`(P4) | 两份 out-1.md **都是** `[A] echo:… #11`；该阶段窗口 mock 仅 1 行 `A ts=1797579287379`（`同号P3 樱桃派`），全日志 `同号P4` 只出现在 `ts=1797579436150`（15:37 修复后） | 一致（「丢 prompt + 共用回复」成立） |
| 修复前 ③ | `proj-1a2881344c4-14`(A) / `…44d2-15`(B) | out `#13` / `#7`；mock `ts=1797579293948` / `…293949`（Δ1ms） | 一致 |
| 修复后 ① | `proj-1a288155066-0`(A) / `…55076-1`(B) | out 各自 `#1`；mock `B ts=1797579429357`（`异号P2 香蕉派`）/ `A ts=1797579429691`（`异号P1 苹果派`），Δ334ms | 一致 |
| 修复后 ② | `proj-1a28815704a-2`(P3) / `…57059-3`(P4) | P3 out `#5`、P4 out `#3`；mock `A ts=1797579436150`（`同号P4 柠檬派`）→ `A ts=1797579442367`（`同号P3 樱桃派`），**Δ6217ms ≈ 6.2s**，两行都是 A；与 mock 页 `seq` 语义（P4 第一轮回 `#3`、P3 第二轮回 `#5`）自洽 | 一致 |
| 修复后 ③ | `proj-1a28815a262-4`(A) / `…5a26f-5`(B) | out `#7` / `#3`；mock `A ts=1797579448985` / `B ts=1797579448994`（Δ9ms） | 一致 |

耗时（6.52s / 8.10s / 12.76s / 4.99s / 6.51s / 5.00s）不落盘（`events.jsonl` 的 ts 冻结在步开始时刻，前几轮已注明），但与 mock ts 跨度自洽：每 turn ≈ delay 3s + 1.5s×2 稳定轮询 ≈ 6.1s，串行两 turn ≈ 12.4s；修复后 ① 的 8.10s 与冷启建窗一致（`…55066-0` createdAt 1797579427942 → 首次发送 1797579429357，约 1.4s 启动开销）。真壳环境：`musedesk-desktop.exe` mtime **15:36:43**、`DevToolsActivePort`=**64598**（mtime 15:36:58）、进程 `musedesk-desktop.exe` PID **27904** 在跑，与「壳 PID 27904 / CDP 64598」一致。文档没把没测的说成测过：三账号、真实站点焦点、`broadcast_prompt`/`handoff_conversation` 仍列在缺口（VERIFICATION.md:1142-1145、README.md:642-646）。

### 非阻断发现

1. **（低，文档/注释精度）锁外路径漏列 `theater_*` 原始命令，且 doc comment 例子有歧义** — `bot_cmds.rs:359-360` 写「two projects that share a bot, or a project plus a manual broadcast」；`VERIFICATION.md:1120-1121` / `rust/README.md:610-611` 只列了 `broadcast_prompt` / `handoff_conversation`。实际上 `theater_inject_message` / `theater_new_side_chat` / `theater_wait_composer` / `theater_extract_reply` / `theater_extract_conversation`（theater_cmds.rs:165-235）也不拿锁、直接读写同一账号窗口，手动广播与在途项目的冲突也不被这把锁阻止（只保证项目派发之间互斥）。修法：doc comment 改成「the lock serialises project dispatches (`WebviewRunner::run`) only; `broadcast_prompt` / `handoff_conversation` / raw `theater_*` commands still drive the same window without it」，两处文档的范围说明同步补上 `theater_*`。
2. **（低，测试健壮性）异号断言会挂起、150ms 负断言可被线程启动延迟掩盖** — `bot_cmds.rs:604-606`：`let _held = first.lock(); let _other = other.lock();` 若回归把 `account_turn_lock` 变成一把全局锁（或同一 `Arc`），同线程二次加同一 std `Mutex` 会**死锁挂起**而不是 clean fail；:593 的 `recv_timeout(150ms).is_err()` 无屏障，spawn 慢时会连退化实现也通过；:599 的 2s 正等待在重载机上有理论 flake 风险。修法：异号断言改为 `assert!(!Arc::ptr_eq(&first, &other));` 后再各拿一次；可选用 `std::sync::Barrier` 让子线程进入 `lock()` 后再开始 150ms 计时；正等待可放到 5s。
3. **（低，文档时间线与遗留调试态）** — `VERIFICATION.md:1112` 的「重编 15:35」与盘上 `musedesk-desktop.exe` mtime **15:36:43**（`DevToolsActivePort` 15:36:58）差约 1.5 分钟，建议写「15:35 开始构建，15:36:43 完成」或直接 15:36。另 `verify-shell/events.jsonl` 在修复前 ① 之前还有 3 条诊断发送（`诊断 单发` ts=1797579254221、`诊断 双发A/B` ts=1797579259000/…59009）和 15:33:49 的 `异号P1 苹果派`（`proj-1a288120523-1`，盘上 completed / 3 dispatches，15:34:19 完成），workspace 里也留有 8 个 `idle / dispatches=0` 的脚本调试项目（`proj-1a28812ebf9-a` … `-f`，对应「botId 当 projectId → os error 3」那次）。这些不影响表内任何结论，但建议第五轮节末加一句「另有脚本调试/探针项目与 3 条诊断发送未计入上表」，便于复现者对行号；表里「mock 只收到 1 次发送」宜写明「该阶段窗口内」（events.jsonl 全文不止 1 行）。
4. **（低，文档计数）** — `rust/README.md:532` 的 `Total Rust tests: 117` 是 P8.4 末的计数；P8.5 新增 1 个单测后 workspace 合计 118，而 Fifth pass 段（README.md:602-611）只写了 `cargo test -p musedesk-desktop` 2 passed。建议在 Fifth pass 段补「Total Rust tests: 118（+1）」。
5. **（极低，实现细节）** — `account_turn_lock` 的 `HashMap` 条目按 `account_id` 只增不删（删账号/删 bot 后残留一个空 `Arc<Mutex<()>>`，量级与账号数相同，无实际影响）；如在意可在删账号路径 `remove`，否则保持现状即可。另 `WebviewRunner::run` 目前只在 `spawn_blocking` 线程上被调用（bot_cmds.rs:451-462），这是「std `Mutex` 阻塞等待不会卡 async worker」的前提，建议在 `WebviewRunner` 注释里写死这条约束，避免日后把 `Executor` 直接搬到 async worker 上时踩坑。

无阻断问题；本轮只改了 `REVIEW.md`（第一行 reviewed-by 注释 + 本节追加），未触碰任何源码 / 测试 / `VERIFICATION.md` / `rust/README.md`；`git status --short` 与复审开始时一致（除 `REVIEW.md` 外仍是 `VERIFICATION.md`、`rust/README.md`、`rust/apps/desktop/src/bot_cmds.rs` 三个未提交文件）。

## § rev17 — P8.6（真壳 `human_gate`「驳回」按钮 / `window.prompt` 对话框，CDP Page 域）复审

**结论：PASS**（无阻断问题；6 条非阻断 nit：控制台输出未留痕、脚本缺 dialog 断言、cdp_client 超时未清 pending、缺口清单只提了一个 `alert`、文档措辞三处、exe 与在跑壳不同构建时间）

### 范围

HEAD 仍 `9a4fb40`（P8.5），`git status --short` 只有 `M VERIFICATION.md`、`M rust/README.md`（`git diff --stat`：+42/-10 —— VERIFICATION +23/-2、README +29/-8）；产品源码 / 测试零改动（`rust/apps/**`、`rust/crates/**`、`rust/scripts/**` 均不在 diff 内）。`VERIFICATION.md` = 新增「### 第六轮（P8.6）…」（:1123-1139）+ 改写缺口里「驳回按钮没点」那条（:1145-1147）；`rust/README.md` = 标题加 `/ P8.6`（:534）、Second pass 的 Not exercised bullet（:575-577）、新增 `Sixth pass (P8.6 …)` 段（:614-624）、`### Next` 覆盖 bullet（:652-659）。仓外 `verify-shell/`：`cdp_client.mjs`（mtime 15:44）+ 新 `run14_reject_button.mjs`（mtime 15:45），其余未动（`mock_muse.py` 仍 15:22）。本轮只读代码 / 盘面 / 仓外脚本，只改 `REVIEW.md`。

独立复跑：`node rust/scripts/ui_smoke.mjs` → **`135 passed, 0 failed, 135 total`**（EXIT=0），与 VERIFICATION:1139 / README:614 一致。未跑 `cargo`（源码零 diff，2 passed 沿用第五轮 / rev16 复跑结果，见 nit 5b）。

### 盘面逐值核对（PASS）

| 项 | 盘上事实 | 与文档 |
|---|---|---|
| A `proj-1a2881ccdbc-6` project.json | `status=failed`、`dispatches=1`、`completedAt=null`、`updatedAt=1797579919163`（15:45:19.163）、`maxDispatches=24`、`brief=驳回A：填理由后驳回`、`name=真壳-驳回-1797579918779` | 一致 |
| A state.json | `in=done(a1)`、`gate=failed(a0, error="驳回：理由从对话框填入")`、`bot=skipped(a0)`、`out=skipped(a0)`；`failed=true`、`completed=false`、`dispatches=1` | 一致（`gate.error` 逐字命中） |
| A events.jsonl | **8 行**：`project.started` → `node.dispatched in` → `node.completed in` → `node.awaiting_human gate` → `node.human_rejected gate text="驳回：理由从对话框填入"` → `node.skipped bot` → `node.skipped out` → `project.failed` | 一致 |
| A artifacts | 目录存在、**0 条目**（`[]`） | 一致 |
| B `proj-1a2881cd1f1-7` | `status=failed`、`dispatches=1`、`gate=failed(a0, error="rejected by human")`、`bot/out=skipped`；events 8 行、第 5 行 `node.human_rejected gate text=null`；artifacts 空 | 一致（与 `graph.rs:801-804` 的 `note.unwrap_or_else(|| "rejected by human")` + `app.js:915/920` 的 `|| ""` → `note || null` 完全吻合） |
| mock 新发送 | `verify-shell/events.jsonl` 仍 **44 行**，末行 `ts=1797579448994`（15:37:28.994）；全文无 `ts ≥ 1797579918000` 的行 | 一致（「0 新发送」成立，且与 `bot=skipped`、`dispatches=1` 互证；`human_gate` 不计派发见 `graph.rs:485-497`，`dispatches=1` 只来自 `in`） |
| 真壳环境 | `tasklist` 有 `musedesk-desktop.exe` PID **27904**；`%LOCALAPPDATA%/com.musedesk.rust/EBWebView/DevToolsActivePort` 首行 **64598**（mtime 15:36） | 一致 |
| 时间线 | A 建 15:45:18.780 → gate awaiting 18.920 → `node.human_rejected` 19.163（Δ243ms）；B 建 19.857 → reject 20.139（Δ231ms） | 与「0.2s 后 failed」自洽（数字本身出自控制台，见 nit 1） |

### 逐项核对

**1. 是真点了按钮，不是 invoke 绕过（PASS，断言见 nit 2）** — `run14_reject_button.mjs:117-122` / `:146-151` 发 `Runtime.evaluate` 执行 `document.querySelector(".node-card .node-gate button:not(.ok)").click()`；选择器与 `app.js:857`（`node-card` 模板串）、`app.js:901-925`（`.node-gate` 内只有 `button.ok`「批准」和无 class 的「驳回」）对得上，点击前有 `if (s.gateBtns.no !== 1) throw`（:114 / :143）钉住「恰好 1 个驳回按钮」。run14 全篇没有 `invoke("project_human_decision")`；反过来 `驳回：理由从对话框填入` 在 `verify-shell/` 里只出现在 `run14_reject_button.mjs:19/104`（`run7_extra.mjs:76` 用的是 `驳回测试`），而它逐字进了 `state.json` 的 `gate.error` 与 `events.jsonl:5` 的 `text` —— 只有 `window.prompt` 真返回了 `promptText` 才可能产生。B 的 `text=null` + `error="rejected by human"` 反向证明 `accept:false → prompt 返回 null → note="" → note||null → null` 的取消链。假阳性风险：无 —— 点不到就 `settle(30_000, …, x.status === "failed")` 超时抛错，`SUMMARY` 不会打印。

**2. `send()` + `Page.handleJavaScriptDialog` 是否真能解开被挂起的 evaluate（PASS）** — 机理正确：`cdp_client.mjs:86-90` 的 `send` 不入 `pending`，被 `window.prompt` 挂住的 `Runtime.evaluate` 永不 await；`Page.javascriptDialogOpening` 在浏览器侧到达（renderer 被挂不影响浏览器进程派事件），handler 里 `call("Page.handleJavaScriptDialog", …)`（run14:25-27）带响应返回；随后 `settle` 的 `ev(snapExpr)` 排在点击 evaluate 之后，dialog 关掉才执行。盘上 `failed` 在 243ms 内落盘，说明链路确实通。`on()` 派发正确（`cdp_client.mjs:36-40`，按 `m.method` 遍历 listener，异常被 catch 不打断 ws 循环）；`id` 由 `evaluate / send / call` 共用同一计数器（:21/:48/:87/:94）→ **不会撞号**；`send` 的响应因 `pending.has(m.id)` 为假而落到 `m.method` 分支被丢弃（:31-40），无副作用。

**3. 诚实性（PASS，缺口清单见 nit 4）** — 没把 invoke 说成按钮：第二轮表（VERIFICATION:1035）仍明写 `project_human_decision {approve:false, note:"驳回测试"}` 是程序化调用，第六轮单列并注明「之前的脚本只能绕过 UI」；`alert` 明确标「只实测过 prompt 类型」。README:654-657 的「已跑 / 未跑」也分开写。唯一不完整处是缺口只提了 `runStep` catch 那一个 `alert`（app.js 实际有 10 处对话框）。

**4. 文档一致性（PASS）** — `grep 驳回 / prompt / 绕过 / Not exercised` 两份文档：除第六轮新节与改写后的缺口句，没有残留「驳回按钮未测」的旧句（VERIFICATION:1035/:1039 是第二轮历史记录，本身正确）。README 标题 :534 已含 `/ P8.6`；:575-577 已把驳回移出「未跑」；`Sixth pass` :614-624 与 VERIFICATION 表 :1136-1137 逐值一致（`{type:"prompt", message:"驳回理由（可选）", defaultPrompt:""}`、`promptText`、`failed`、`bot/out skipped`、`1 dispatch`、`8 events`、`no artifacts`、`0 mock sends`）；`### Next` :652-659 的「仍缺」清单 = 多 sink subgraph / 不可解析评审回复 / 三账号 / 真实站点焦点 / alert。`Total Rust tests: 117`（:532）本轮无新增测试，不需改。

### 非阻断发现

1. **（低，证据留痕）run14 的控制台输出没落盘** — VERIFICATION:1136 的 `Page.javascriptDialogOpening {type:"prompt", message:"驳回理由（可选）", defaultPrompt:""}`、`sub=running · 1/24 次派发`、`0.2s` 三项只能从 run14 的 stdout 复核；`verify-shell/` 里 15:45 只新增 `cdp_client.mjs`（15:44）与 `run14_reject_button.mjs`（15:45），没有 `run14.out`。盘上能独立证明的是「`promptText` 落进 `gate.error` / `event.text`」与最终状态（已逐值核对，成立），对话框载荷本身属「按脚本输出采信」。修法：`node run14_reject_button.mjs 64598 2>&1 | tee verify-shell/run14.out`，或在脚本末尾 `fs.writeFileSync(path.join(import.meta.dirname,"run14.out"), JSON.stringify({A:{pid:pidA,final:finalA,dialogs:dialogsA}, B:{pid:pidB,final:finalB,dialogs:dialogsB}}))`。

2. **（低，脚本断言）`dialogs` 只打印不断言，点击的 evaluate 响应被丢弃** — run14:128-130 / :157-159 仅 `console.log`，没有 `if (dialogsA.length !== 1 || dialogsA[0].type !== "prompt") throw`；`cdp.send` 不登记 `pending`（`cdp_client.mjs:86-90`），所以 `.click()` 若抛异常（选择器空）没有任何输出。当前不会假阳性（点不到 → `settle` 30s 超时抛错），但若日后 UI 改成不弹 prompt 直接提交（`note=""`），脚本照样「通过」，只有人工读 error 文本才发现；另外 handler（run14:20-31）对任何 dialog 类型都用同一 plan 自动 accept，`runStep` catch 的 `alert` 若意外出现会被静默吞掉。修法：settle 后加 `if (dialogsA.length !== 1 || dialogsA[0].type !== "prompt") throw new Error("unexpected dialogs " + JSON.stringify(dialogsA));`，handler 首行 `if (p.type !== "prompt") console.log("[dialog] unexpected type", p.type);`。

3. **（极低，cdp_client nit）超时分支不清 `pending`，`on()` 无退订** — `evaluate` 的定时器（:50-57）与 `call` 的定时器（:96-102）超时时只 `resolve({__timeout:true})`，不 `pending.delete(i)`：entry 永驻 Map，晚到的响应还会再调一次已 resolve 的 `resolve`（无害，泄漏量级 = 超时次数）。修法：`pending.delete(i)` 写进 timeout 回调（或 resolve 回调统一删）。`on()`（:108-111）无 unsubscribe，本脚本只 connect 一次，无实际影响。

4. **（低，缺口清单不完整）app.js 的 JS 对话框不止一个 `alert`** — 全仓 `alert(` 5 处（app.js:155 / 203 / 1052 / 1073 / 1283）、`window.confirm(` 5 处（:101 删账号 / :198 删 Bot / :567 删连线 / :872 删节点 / :1363 删节点）。VERIFICATION:1146-1147 与 README:656-657 只提 `runStep` catch 的 `alert(...)`。本轮真壳只实测了 `prompt` 类型，这 10 处 confirm/alert 都没走过 dialog handler，而 run14 的 handler 会自动 accept 它们（`promptText` 对非 prompt 类型被忽略）。建议两处改成「真壳只实测过 `prompt`（驳回按钮）；`alert` 5 处（含 runStep catch）与 `confirm` 5 处（删账号/Bot/连线/节点）未实测，CDP 脚本目前会自动 accept 它们」。

5. **（极低，文档措辞）** —
   (a) VERIFICATION:1136「events 8 条（`node.awaiting_human gate` → …）」列的是**后 5 条**，前 3 条是 `project.started` / `node.dispatched in` / `node.completed in`，建议写「8 条，后 5 条为 …」。
   (b) VERIFICATION:1139 的「`cargo test -p musedesk-desktop` 仍 2 passed」本轮未重跑（`rust/apps/desktop/src/bot_cmds.rs` 内容 == HEAD、无 diff），宜标「沿用第五轮 / rev16 复跑结果」；`ui_smoke` 我已复跑 135。
   (c) 缺口节（VERIFICATION:1145-1147）这条现在是「已跑通」的陈述，混在「未验证」列表里读着别扭；建议压成只留 alert/confirm 的缺口句，已跑通部分留在第六轮表里说。
   (d) VERIFICATION:1035 的第二轮驳回行（invoke 路径）可加一句「（按钮 UI 路径见第六轮 :1123）」，方便从旧记录跳过来。

6. **（极低，环境留痕）盘上 exe 与在跑的壳不是同一次构建时间** — `rust/target/debug/musedesk-desktop.exe` mtime **15:42**，而在跑的壳 PID 27904 起于 **15:36:58**（`DevToolsActivePort` mtime 15:36、端口 64598 至今未变）。源码无 diff（`bot_cmds.rs` 内容 == HEAD，仅 mtime 15:41 被碰过），两个二进制同源、不影响任何结论；但 VERIFICATION:1139 写「未重编」时最好点明「壳是 15:36 的构建，15:42 的 exe 是复审期 cargo 复跑重链，源相同」，免得后来人看到 exe 比壳新而怀疑测的是旧二进制。

无阻断问题；本轮只改了 `REVIEW.md`（第一行 reviewed-by 注释 + 本节追加），未触碰任何源码 / 测试 / `VERIFICATION.md` / `rust/README.md` / 仓外脚本；`git status --short` 与复审开始时一致，只多了 `M REVIEW.md`（即 ` M VERIFICATION.md`、` M rust/README.md`、` M REVIEW.md` 三项），未 commit、未 checkout。

### 主线程处理（rev17 之后，commit 前）

- **nit 1（已修）** — `run14_reject_button.mjs` 的 stdout 现在同时写入 `verify-shell/run14.out`（UTF-8，含两处 dialog 载荷）；加落盘后重跑一轮：`proj-1a2882200fa-8`（A，`gate.error="驳回：理由从对话框填入"`）/ `proj-1a28822050c-9`（B，`gate.error="rejected by human"`、`node.human_rejected` text `null`），均 `failed`、dispatches 1、8 events、artifacts `[]`、mock `events.jsonl` 仍 44 行。VERIFICATION 第六轮补了「复现第二轮」一句。
- **nit 3（已修一部分）** — `cdp_client.mjs` 的 `evaluate` / `call` 超时分支改为 `pending.delete(i)` 后再 `resolve({__timeout:true})`；`on()` 无退订保留（脚本一次性运行，不需）。
- **nit 4（已修）** — 缺口句改成缺口口吻并覆盖全量：`app.js` 5 处 `alert(`（:155 / :203 / :1052 / :1073 / :1283）与 5 处 `window.confirm(`（:101 / :198 / :567 / :872 / :1363）都没在真壳走过，run14 的 handler 只实测 `prompt`、别的类型按 `plan` 自动接受。README Next 同步。
- **nit 5（已修）** — (a) 表 A 写「events 8 条（后 5 条：…）」；(b) 第六轮末改「未重编、未重跑 cargo test（上轮 2 passed）；`ui_smoke` 重跑 135 passed」；(c) 把「已跑通」陈述移出缺口、缺口句只留 JS 对话框；(d) 第二轮「闸门驳回」行加「（按钮 UI 路径见第六轮）」。
- **nit 6（已修）** — 第六轮末补：壳起于 15:36:58，盘上 exe mtime 15:42:09 是提交前同源再次构建。
- **nit 2（未修，留 nit）** — run14 仍不显式断言 `dialogsA.length === 1 && type === "prompt"`，也不校验点击 `Runtime.evaluate` 的响应。

（此段由主线程在复审后追加；只改了 `REVIEW.md` 这一段 + 上文列出的 `VERIFICATION.md` / `rust/README.md` / 仓外 `verify-shell/` 两脚本。）

## § rev18 — P8.7（`subgraph` 多 sink 子项目 / `{sinkId: out}` 聚合）复审

**结论：PASS with non-blocking findings**（0 阻断；5 条非阻断：README 目录注释旧计数、失败首跑的子错误文本未落盘、run15 无断言恒退出 0、run15 文件头注释过期、文档两处措辞）

### 范围

HEAD `9f4cee9`（P8.6）；`git status --short` 为 ` M VERIFICATION.md`、` M rust/README.md`、` M rust/crates/musedesk-runtime/tests/p7_kinds.rs`（`git diff --stat`：`3 files changed, 116 insertions(+), 11 deletions(-)`）；产品源码 / 实现零 diff（`rust/crates/**/src`、`rust/apps/**`、`rust/scripts/**` 均不在内）。仓外 `verify-shell/` 新增 `run15_subgraph_multisink.mjs` + `run15.out`（mtime 16:01）。本轮只改 `REVIEW.md`。

**独立执行**

- `cargo test --offline --config 'source.tuna.registry="sparse+https://mirrors.tuna.tsinghua.edu.cn/crates.io-index/"' -p musedesk-runtime --test p7_kinds` → `running 13 tests` / `test result: ok. 13 passed; 0 failed; 0 ignored`，含 `subgraph_with_several_sinks_forwards_an_object_keyed_by_sink_id ... ok`。
- `node rust/scripts/ui_smoke.mjs` → `135 passed, 0 failed, 135 total`（本轮未改 UI，文档也如实写「未重跑」）。
- `#[test]` 计数（grep；`rust/crates`、`rust/apps` 里无 `macro_rules!` 生成测试）：core 29（graph_flow 29）；runtime 89（p2_parity 23 / p3_flow 13 / p5_graph_edit 4 / p6_pool 26 / p7_kinds 13 / runtime_flow 10）；合计 **118**；desktop `bot_cmds.rs` 2 → 含 desktop 120。`git show HEAD:…p7_kinds.rs` 为 12。
- 环境：PID 27904 存活（`StartTime 15:36:56`，文档写 15:36:58，2s 差不影响结论）；64598 / 8765 在 LISTEN；`rust/target/debug/musedesk-desktop.exe` mtime 15:42:09。

### 盘面逐值核对（PASS）

| 项 | 盘上事实 | 与文档 |
|---|---|---|
| 父 `proj-1a2882ba1b0-d` project.json | `status=completed`、`dispatches=6`、`maxDispatches=24`、`completedAt=1797580890632` | 一致 |
| 父 state.json | `in`/`sg`/`out` 全 `done`（`attempt=1`）；`sg.output == {"dispatches":3,"out":{"x":{"k":"x","v":"multi"},"y":{"k":"y","v":"multi"}},"projectId":"proj-1a2882ba1a2-c"}` 逐键=文档 | 一致 |
| 父 events.jsonl | **10 行**：`project.started` → `node.dispatched in` → `node.completed in` → `node.dispatched sg` → `node.subgraph sg "project proj-1a2882ba1a2-c: 3 dispatch(es), completed=true failed=false cancelled=false"` → `node.completed sg` → `node.dispatched out` → `node.artifact out` → `node.completed out` → `project.completed` | 一致 |
| 父 `artifacts/out-1.md` | **53 字节**，逐字节 == `{"x":{"k":"x","v":"multi"},"y":{"k":"y","v":"multi"}}`（无换行） | 一致 |
| 子 `proj-1a2882ba1a2-c` | 只有 `project.json`（1268B，我独立算 sha256 前 16 hex = `24e11c772926651a`）+ 空 `artifacts/`；无 `state.json` / `events.jsonl` / `cache.json`；`status=idle`、`dispatches=0` | 一致（`run15.out` 跑前/跑后快照均 `{"artifacts/":"dir","project.json":"24e11c772926651a:1268"}`） |
| mock | `verify-shell/events.jsonl` **44 行**，max ts=1797579448994 < 这两次运行的 createdAt（1797580709492 / 1797580890544），全文无 `ts ≥ 1797580890000` → 0 新发送 | 一致 |
| 失败父 `proj-1a28828de74-b` | `status=failed`、`dispatches=9`、`sg` `attempt=2`/`failed`/`error="subgraph sg: project proj-1a28828de6a-a failed (3 dispatch(es))"`、`out` `skipped`、**10 events**（2×`node.subgraph` failed=true、`node.retrying`、`node.failed`、`node.skipped out`、`project.failed`） | 一致 |
| 失败子 `proj-1a28828de6a-a` | 只有 `project.json`（1224B，模板 `X:{{in}}` / `Y:{{in}}`）+ 空 `artifacts/`；`idle`；无 state/events | 一致（除 x/y 错误文本，见发现 2） |

### 逐项核对

1. **新测确实打中多 sink 聚合，能抓「只转发首个 sink」回归（PASS）** — `executor.rs:1064-1071` 的 `sinks` = 子图里**没有任何出边**的节点；子图 `in→x`、`in→y` ⇒ `sinks=[x,y]`（len 2）→ 走 `:1086-1092` 的 else 分支逐 sink `insert(s, sink_value(s))`（`sink_value` 在 `:1079-1081` 拆 transform 的 `{"out": …}` 包装）。测试（`p7_kinds.rs:426-480`）：`:468` 断言 `sg["out"] == {"x":{"k":"x","v":"multi"},"y":{"k":"y","v":"multi"}}`，`:469` 断言 `sg["dispatches"]==3`，`:471-477` 断言父 `dispatches==1+3+1`，`:478-479` 断言 `out-1.md` 同时含 `"k":"x"` 与 `"k":"y"`。若实现退回 `sinks.len()==1` 分支取 `sinks[0]`（或只 insert 首个 sink），`sg["out"]` 变成 `{"k":"x","v":"multi"}`、`out-1.md` 缺 `"k":"y"`，`:468` 与 `:479` 双双失败；若某个 sink 未 done，`sink_value` 返回 `Null`，`:468` 同样失败。派发算术与 `Fanout` 语义一致：测试父图无 `in`，`sg` 无入边 → `enqueue_ready` 直接派发（`graph.rs:442-520`，每节点 `st.dispatches += 1` 在 `:509`）；`run_subgraph` 子跑完后发 `Fanout{extra: child.state.dispatches}`（`executor.rs:1035-1046` `graph.rs:683-688` 只加 `dispatches`、不动 attempt）→ `sg 1 + 子 3 + out 1 = 5`（实跑 13/13 绿）；真壳父图多一个 `in`（+1）⇒ 6（盘上 `dispatches=6`）。`sg` 的 `_inputs` 未使用（`executor.rs:984`），父图无 `in` 不影响。

2. **比较按值、不依赖 Map 顺序；无 flaky（PASS）** — `:468` 是 `assert_eq!` 对 `serde_json::Value`（Map 相等），不是序列化字符串比较；全仓 `Cargo.toml` 无 `preserve_order`（grep 空）⇒ `Map=BTreeMap`，相等按 key/value 且与插入顺序无关。`temp_dir`（`:29-34`）= `%TEMP%\musedesk-p7-{tag}-{pid}`，本测 tag `subgraph-multisink` 在 13 个测试里唯一，与 `subgraph` / `subgraph-state` 等不撞；断言只用固定 `now=3_000`，无 sleep / 时间 / 并行共享状态依赖。`:479` 的 `contains` 依赖 compact 序列化（OutputFile 写盘走 `Value::to_string()`，`executor.rs:563`），确定性成立。

3. **文档一致性（PASS；1 条存量旧数见发现 1）** — grep 两份文档：「只在 `p7_kinds` 单测里覆盖」只剩 `VERIFICATION.md:1152` 作为「旧缺口句…不成立」的引用；缺口条目 `:1193` 已重写「已跑通单 sink（第一轮 `proj-1a287d222c3-4`）与多 sink（第七轮 `proj-1a2882ba1b0-d`）…仍缺 Skipped sink 的 `null` 聚合 / 两层嵌套」；`:1040` 第二轮历史句改为「（`merge_judge.judgeBotId` 见第四轮、`subgraph` 多 sink 见第七轮；…）」在历史语境读得通。`rust/README.md`：标题 `:534` 已含 `/ P8.7`；`:575-578` 改为「Not exercised in the shell at that point: … — added in the seventh pass below」；`:628-641` 新增 `Seventh pass (P8.7 …)`；`:672-676` 的 Next 缺口改为「Skipped sink / 两层嵌套 / 不可解析 judge 回复 / 三账号 / 真实站点焦点」。`ui_smoke` 没冒充实跑：`VERIFICATION.md:1169` 写「未重跑（未改 UI，上轮 135）」、`README:628` 写「`ui_smoke` not re-run / still 135」。

4. **新节每个数字 / 字符串对盘（PASS）** — 见上表：`proj-1a2882ba1b0-d` / `proj-1a2882ba1a2-c`、dispatches 6（in 1 + sg 1 + 子 3 + out 1）、10 events、`node.subgraph` 文本逐字、`sg` output 串逐键、`out-1.md` 53B 逐字节、子目录快照串（sha256[:16] + `:1268`，独立复算 `24e11c772926651a` 吻合）、mock 44 行 / 0 新发送、失败父 `-b` 9 dispatches / sg attempt 2 / error 串 / out skipped、失败子 `-a` idle + `X:{{in}}` / `Y:{{in}}`，`p7_kinds` 12 → **13 passed** 实跑确认。唯一未落盘的是失败首跑的子节点错误文本（见发现 2）。

5. **`run15_subgraph_multisink.mjs` 无假阳性（PASS；缺断言见发现 3、旧注释见发现 4）** — 真点按钮：`:87` `document.getElementById("wb-start").click()`，`#wb-start` 在 `ui/index.html:130`，handler 在 `app.js:1254-1256` → `runStep("project_start", …)`，不是 invoke 绕过。先快照（`:84-85` `snapDir(ids.child)`，在 click 之前）再跑，结束后再快照并比较（`:124-126`）。等待循环（`:92-104`）最长 30s，条件 `!s.busy && status ∉ {idle, running}`，`done` 落盘；`final` 经 `get_project / project_graph_state / project_events / project_artifacts / project_artifact_text` 取回（`:107-121`），`run15.out` 里 `done: true`、`childDirUnchanged: true`、`status:"completed"`、`dispatches:6`，项目 id 正是盘上 `-d`/`-c`。文件内无 `cut`（grep 0）。缺陷是**没有任何断言 / 非零退出**：若 `#wb-start` 静默无效会 30s 后 `done:false` 仍打印 `final` 并写 `run15.out` 退出 0；`childDirUnchanged:false` 也只是打印——但本次实跑三方吻合，没有发生假阳性。

6. **测试计数（PASS）** — 见「独立执行」：118 = core 29 + runtime 89（与文档「crates total 117 → 118 = core 29 + runtime 89, desktop crate has 2 more」一致）；无宏生成测试；HEAD p7_kinds 12 → 13。

### 非阻断发现

1. **（低，文档事实增量）`rust/README.md:38` 目录注释仍是旧数** — `tests/p7_kinds.rs  # 12 tests (...)`，加测后实为 13，且 `:628` 自己已写「(12 → 13)」，同一文件前后矛盾；括号里的主题列表也没提 multi-sink subgraph。修：改成 `# 13 tests (…, multi-sink subgraph)`。（`:532` 的 `Total Rust tests: 117` 属 P8.0 历史段，保持原样合理。）

2. **（低，证据留痕）失败首跑的 `x`/`y` 错误文本只能按脚本输出采信** — `VERIFICATION.md:1172` 引的 `transform: template is not valid JSON after substitution: expected value at line 1 column 1` 在盘上无落点：嵌套执行器 `persist=false`（`executor.rs:186` `nested` / `:1018` 调用）所以子项目没有 events/state；`run15.out` 已被第二次（成功）运行覆盖，只含 `-c`/`-d`。盘上可独立证的是：父 `-b` failed / 9 dispatches / `sg` attempt 2 / error `subgraph sg: project proj-1a28828de6a-a failed (3 dispatch(es))` / 10 events，以及子 `project.json` 模板 `X:{{in}}`/`Y:{{in}}` 与 `idle`；错误串前缀在 `executor.rs:737` 逐字存在，子 `dispatches=3`（in + x + y 都派发，`graph.rs:731-780` 非 retry 失败不拦兄弟节点）与「x/y 都报」自洽。修：首跑也落盘（如 `run15_fail.out`），或把该句标「按首跑 stdout 采信」。

3. **（低，脚本无断言）`run15_subgraph_multisink.mjs` 恒退出 0** — 缺 `if (!done) throw`、`if (!childDirUnchanged) throw` 与对 `final.status === "completed"` / `sg.output` 两键的断言（`:105-130` 只 `console.log` + 写文件）。本次无假阳性（`done:true` + 盘面互证），但下次按钮禁用 / 页面异常时脚本仍会「静默通过」。修：`:126` 之后加 `if (!done) throw new Error("run did not finish");`、`if (JSON.stringify(childBefore) !== JSON.stringify(childAfter)) throw new Error("child dir changed");`，并解析 `final` 断言 `status==="completed" && JSON.parse(final).runs.sg.output.dispatches===3`。

4. **（极低，脚本注释过期）`run15_subgraph_multisink.mjs:1-4` 文件头还是第一版误配的描述** — 写「子项目 in → x(transform `X:{{in}}`) … → 子图输出 `{ x: "X:…", y: "Y:…" }`」，与脚本正文 `:48-49` 的模板 `{"k":"x","v":"{{in}}"}` / 实际输出 `{x:{"k":"x","v":"multi"},y:{"k":"y","v":"multi"}}` 对不上。修：改注释。

5. **（极低，文档措辞）** — (a) `VERIFICATION.md:1150` 标题与 `:1193` 沿用旧简写 `{sinkId: out}`；实际聚合是 `{ <sinkId>: <该 sink 节点的 out 端口值> }`（`executor.rs:1063-1092`），建议写成 `{ <sinkId>: value }`（同 `:644`）或「`{sinkId: sink 的 out}`」；(b) `:1163` 表行首「子目录」应为「子项目目录」。

无阻断问题；本轮只改了 `REVIEW.md`（第一行 reviewed-by 注释 + 本节追加），未触碰任何源码 / 测试 / `VERIFICATION.md` / `rust/README.md` / 仓外脚本 / git 状态（未 commit、未 checkout）；改完后 `git status --short`：` M REVIEW.md`、` M VERIFICATION.md`、` M rust/README.md`、` M rust/crates/musedesk-runtime/tests/p7_kinds.rs`。

### 主线程处理（rev18 之后，commit 前）

- **nit 1（已修）** — `rust/README.md:38` 目录注释改为 `# 13 tests (…, subgraph isolation + multi-sink aggregation, …)`。
- **nit 2（已修措辞）** — VERIFICATION 第七轮附注补「首跑 stdout 未单独留档（`run15.out` 被成功那次覆盖），盘上可证的是父项目 `failed` / 9 dispatches / `sg` attempt 2 / 10 events 与子项目 `project.json` 的 `X:{{in}}`、`Y:{{in}}` 模板」；未重跑首跑。
- **nit 4（已修）** — `run15_subgraph_multisink.mjs:1-5` 头注释改成实际模板 `{"k":"x","v":"{{in}}"}` / `{"k":"y","v":"{{in}}"}`，并注明模板必须替换后仍是合法 JSON（首版 `X:{{in}}` 会让子项目 x/y config error → sg 重试 → failed）。
- **nit 5（已修）** — VERIFICATION 第七轮标题与缺口句、附注的 `{sinkId: out}` → `{<sinkId>: <sink 的 out>}`；表行首「子目录」→「子项目目录」；1152 行对旧缺口句的引用保留原文（是引述）。
- **nit 3（未修，留 nit）** — `run15_subgraph_multisink.mjs` 仍无退出码断言（`done:false` / 子目录变化也照打 `final` 写 `run15.out`）；本次实跑 `done:true` 且盘面三方吻合。

（此段由主线程在复审后追加；只改了 `REVIEW.md` 这一段 + 上文列出的 `VERIFICATION.md` / `rust/README.md` / 仓外 `verify-shell/run15_subgraph_multisink.mjs` 注释。）

## § rev19 — P8.8（`merge_judge` 异常分支：不可解析 / 单候选 / 禁用评审 / 11 候选）复审

**结论：PASS with non-blocking findings**（0 阻断；7 条非阻断：中间重跑 `-f` 未入文档且 mock 计数只算最终一跑、`{seq}` 字母来源里 N 页张冠李戴、单候选候选块只举了 B1 的 `#15`、缺口列表「多个数字」的覆盖说法不成立、`run16` 脚本无断言且等待循环不校验结束、`mock_muse.py` docstring 与实现不符、"真实站点不会逐字重复" 是未验证推断）

### 范围

HEAD `9c4856e`（P8.7，2026-12-18 16:09:15 +0800）；`git status --short` 为 ` M VERIFICATION.md`、` M rust/README.md`（`git diff --stat`：`2 files changed, 65 insertions(+), 7 deletions(-)`）；产品源码 / 测试 / UI / `rust/scripts/**` 零 diff，`rust/target/debug/musedesk-desktop.exe` mtime `15:42:09`（早于 HEAD 提交与 16:23 起的运行）→ **未重编**属实。仓外 `verify-shell/`：`mock_muse.py` mtime 16:25:07（`{seq}`）、`run16_judge_abnormal.mjs` 16:30:33、`run16.out` 16:31:44、`events.jsonl` 16:31:39。本轮只改 `REVIEW.md`。

**独立执行**

- `git diff` 逐行核对两份文档：`VERIFICATION.md` 新增「### 第八轮（P8.8）…」整段（表 6 行 + 候选块 + mock 计数 + baseline 发现）与缺口列表两处（重写 `merge_judge` 条目、新增 baseline 条目）；`rust/README.md` 标题 `:534` 加 `/ P8.8`、`:644-660` 新增 `Eighth pass (P8.8 …)`、`:690-700` `### Next` 缺口段同步（`unknown judgeBotId` 改 unit-only、`merge_judge` edges 移入已跑、补 baseline 说明）。无其它改动。
- `cargo test -p musedesk-runtime --test p7_kinds --offline --config 'source.tuna.registry="sparse+https://mirrors.tuna.tsinghua.edu.cn/crates.io-index/"'` → `running 13 tests` / `test result: ok. 13 passed; 0 failed; 0 ignored`（0.48s），含 `judge_bot_picks_a_candidate_by_number ... ok`。
- 盘面：`%APPDATA%/com.musedesk.rust/workspace/projects/` 下本轮 8 个目录（`-e`、`-f`、`-10`…`-15`），逐个读 `project.json` / `state.json` / `events.jsonl` / `artifacts/`；`verify-shell/events.jsonl` **65 行**（本轮前 44 行，见发现 1）。
- CDP `http://127.0.0.1:64598/json` → 仅 1 个 target `('page', 'MuseDesk', 'http://tauri.localhost/')`。

### 盘面逐值核对（PASS）

| 项 | 盘上事实 | 与文档 |
|---|---|---|
| A `proj-1a288464b03-10` | `status=failed`、`dispatches=5`、`maxDispatches=24`；runs `in done/1`、`pool done/1 (ok=2,failed=0)`、`judge failed/2 error="merge_judge judge: judge bot bot-1a2883f5ce9-0 did not name a candidate number (1..=2): \"not-a-number-g\""`、`out skipped/0`；**16 events**：`node.retrying` `…(1..=2): "not-a-number-e"` → `node.artifact judge-2.md` → `node.failed` `…(1..=2): "not-a-number-g"` → `node.skipped out` → `project.failed`；artifacts `judge-1.md` 14B=`not-a-number-e`、`judge-2.md` 14B=`not-a-number-g`、2 份 pool 产物（125B/124B） | 一致（19.0s = `elapsedMs 18994`） |
| B1 `proj-1a2884695b2-11` | `failed`、`dispatches=4`；`judge failed/2` `…(1..=1): "2-c"`；**14 events**（`node.retrying` `"2-a"` → `node.failed` `"2-c"` → `node.skipped out`）；`judge-1.md`=`2-a`、`judge-2.md`=`2-c`、1 份 pool 产物 | 一致（15.2s = 15242） |
| B2 `proj-1a28846d191-12` | `completed`、`dispatches=4`、`completedAt` 有值；`judge done/1` output 逐键 = `{"choice":1,"judge":"bot-1a2883f5cfc-1","keywords":[],"out":"… #17","score":0,"scores":[{"botId":"bot-1a287a847d3-0","choice":1,"score":0}]}`；**13 events** 以 `project.completed` 收尾；`judge-1.md` 1B=`1`、`out-1.md` 125B = A 回声 `#17`、1 份 pool 产物 | 一致（10.8s = 10829） |
| C `proj-1a28846fc69-13` | `failed`、`dispatches=4`；`judge failed/1 error="merge_judge judge: judge bot bot-1a28808fb6d-0 is disabled"`、**无 `node.retrying`**；**13 events**；artifacts 仅 2 份 pool 产物；`run16.out` `restored J: {"id":"bot-1a28808fb6d-0","enabled":true}` | 一致（9.7s = 9737；表格未写 events 数，盘上 13） |
| D1 `proj-1a2884722c4-14` | `completed`、`dispatches=3`；`judge done/1` `choice:2`、`out:"b"`、`scores` 11 项 `botId:""`/`choice:1..11`/`score:0`；`t` output `["a".."k"]`；**10 events**；`judge-1.md` 3B=`2-a`、`out-1.md` 1B=`b` | 一致（5.7s = 5668） |
| D2 `proj-1a288473932-15` | `completed`、`dispatches=3`；`judge done/1` `choice:11`、`out:"k"`、`scores` 11 项；**10 events**；`judge-1.md` 2B=`11`、`out-1.md` 1B=`k` | 一致（5.7s = 5663） |
| 首跑 `proj-1a2883f5d18-e` | `failed`、`dispatches=5`；`judge failed/2`、`error="等待「mock-K」回复超时（240s）"`；**15 events**（`node.retrying` `…(1..=2): "not-a-number"` → `node.failed` 超时）；artifacts 仅 `judge-1.md` 12B=`not-a-number` + 2 份 pool 产物，**无 `judge-2.md`** | 一致 |
| 中间重跑 `proj-1a288439b90-f` | `failed`、`dispatches=5`；**16 events**；`node.retrying` `…(1..=2): "not-a-number-a"` → `node.failed` `…(1..=2): "not-a-number-c"`；`judge-1.md`=`not-a-number-a`、`judge-2.md`=`not-a-number-c`；K 页全新（字母从 a 起） | 文档未提（见发现 1） |
| mock `events.jsonl` | 65 行；本轮前 44 行（A 27 / B 16 / J 1）→ 现 A 33 / B 20 / J 2 / K 6 / N 2 / L 1 / M 1 | tag 总数一致；「本轮新发送 13 次」只对最终一跑（见发现 1） |
| 候选块 prompt（实录） | L：`1. [bot-1a287a847d3-0] [A] echo:… #17` + `…（1 到 1 之间的一个整数）…`；N：同形但 `#15`；J/M：`1. [-] a` … `11. [-] k` + `…（1 到 11 之间的一个整数）…` | 一致（`#15/#17` 细节见发现 3） |

### 逐项核对

1. **改动范围与文档内容（PASS）** — 只有 `VERIFICATION.md` / `rust/README.md` 两份文档有 diff（`git diff --stat` 2 files），无源码 / 测试 / `ui_smoke` 改动；README 自述「no source change, no rebuild, `ui_smoke` not re-run / still 135」与 exe mtime / 前文 135 一致。表格 6 行的项目 id、状态、耗时、dispatches、events 数、错误串、artifacts 内容逐值对盘全部吻合（见上表）；`-e` 段落的 5 项数字（failed / 5 dispatches / attempt 2 / 15 events / 无 `judge-2.md`）也全部成立。缺口列表两处（重写 `merge_judge`、新增 baseline）事实成立，唯「多个数字」一句的覆盖说法不成立（发现 4）。

2. **六个项目盘面（PASS）** — 见上表。`dispatches` 记账与源码一致：`graph.rs:509` 每次入队派发 `st.dispatches += 1`；`graph.rs:735-776` retryable 且 `attempt < max_attempts` 时 `attempt += 1` 并 `st.dispatches += 1`（发 `node.retrying`），config 失败走 `:760-769` 直接 `Failed`（attempt 1、无 retry）；`executor.rs:1160-1174` 池子 `extra = planned.saturating_sub(1)` 在循环**前**用 `Fanout` 记账（`graph.rs:683-688` 只加 `dispatches`）。于是 A = in1 + pool1 + extra1 + judge2 = **5**；B1 = in1 + pool1 + extra0 + judge2 = **4**；B2 = in1 + pool1 + judge1 + out1 = **4**；C = in1 + pool1 + extra1 + judge1 = **4**；D1/D2 = t1 + judge1 + out1 = **3**；`out` 被 `skipped` 不计。六个项目全部对得上。

3. **mock 次数与 prompt 块（PASS，2 处文档细节见发现 1/3）** — 65 行按 tag 计数 A 33 / B 20 / J 2 / K 6 / N 2 / L 1 / M 1，与文档所列总数一致；最终一跑的 13 次（A4 / B2 / K2 / N2 / L1 / J1 / M1）与六场景 turn 数逐项吻合（A 场景 A、B 各 1 + K 2；B1 A 1 + N 2；B2 A 1 + L 1；C A、B 各 1 + J 0；D1 J 1；D2 M 1）。候选块逐字核对：单候选 `1. [bot-1a287a847d3-0] [A] echo:…` + `只回复入选候选的编号（1 到 1 之间的一个整数），不要解释。`；11 候选 `1. [-] a` … `11. [-] k` + `…（1 到 11 之间的一个整数）…`，与 `executor.rs:935-942`（空 botId 渲染成 `-`）一致。

4. **`run16_judge_abnormal.mjs` 与 `run16.out`（PASS；无断言见发现 5）** — 真点按钮：`:88` `document.getElementById("wb-start").click()`（`#wb-start` handler → `runStep("project_start")`），不是直接 invoke `project_start`；`create_project` 后才 `refreshWorkbench / selectProject / switchTab`。等待循环（`:91-97`）`!busy && status ∉ {idle, running}` 才 break：点击后 250ms 内即使还没置 `busy`，`status==="idle"` 也会继续等，不会假阳性；六场景实跑状态迁移 `busy:true/idle → busy:false/completed|failed` 与盘面 pids 一一对应，`elapsedMs` 与文档秒数一致。`connect(port)` 默认 `match="tauri.localhost"` + title 回退 `=== "MuseDesk"`：64598 上 `/json` 只有主窗口一个 target（`title="MuseDesk"`, `url="http://tauri.localhost/"`），mock 页标题是 `mock-muse <tag>`，不会误命中，不影响结论。文件头注释（`:1-11`）与实际脚本正文（账号 / URL / 六个场景 / 断言对象）一致。缺陷：脚本恒退出 0、无任何断言、60s 上限后不检查 `busy`（见发现 5）。

5. **源码侧陈述（PASS）** — baseline：`bot_cmds.rs:314` `let baseline = last_reply(&win).await.unwrap_or_default();`，`:325` `if current.is_empty() || current == baseline { stable = 0 }`，超时分支 `:340-345` `if candidate.is_empty() → Err("等待「{name}」回复超时（240s）")`，与文档引用的行号 / 行为逐字一致；`-e` 盘上 `error=等待「mock-K」回复超时（240s）`、只有 `judge-1.md` 也吻合（K 两次发送 ts 16:23:15 / 16:23:19，间隔 4.7s ≈ 1.5s×2 稳定轮询 + 回复延迟，之后 240s 才超时）。`parse_choice`（`executor.rs:1656-1669`）：从第一个 ASCII 数字起累加、遇非数字即 `break`、结果须在 `1..=n`，所以 `"2-a"`→2（n=1 时越界→None）、`"11"`→11、`"not-a-number-e"`→None，与文档一致。`run_judge`（`:909-957`）：`unknown judge bot {bid}`（`:915`）与 `is disabled`（`:917`）走 `NodeFail::config`（`:116-121` `retryable:false`，不重试）；`did not name a candidate number (1..=n): {:?}`（`:951-956`）走 `NodeFail::retryable`（重试 1 次，`maxAttempts=2`）。`candidate_texts`（`:1698-1739`）对纯字符串候选给 `botId=""`，与 D1/D2 的 `scores` 一致。

6. **`p7_kinds`（PASS）** — 13 passed / 0 failed（含 `judge_bot_picks_a_candidate_by_number`），本轮未改测试，与文档「未重编、未重跑 cargo test」不冲突。

### 非阻断发现

1. **（低，证据/文档）中间重跑 `proj-1a288439b90-f` 未入文档，且 mock 计数「本轮 13 次」实为整轮 21 次** — 盘上 `-f`（16:27:41，A 场景重跑，`{seq}` 已在 16:25 加好、K 账号被 hibernate 后全新页 → `not-a-number-a` / `not-a-number-c`、16 events、stdout 被最终 `run16.out` 覆盖）是文档「K 页保留了上一跑的气泡，`{seq}` 字母从 e 起」里的那个「上一跑」，但文档只提了 `-e`（固定 `?reply=not-a-number`）这一跑，没提 `-f`；`-e` 的 K 页在 URL 改成 `?reply=not-a-number-{seq}` 时已被 `update_account + hibernate_account` 关掉，留不下 e 起的气泡。另外 `events.jsonl` 本轮前 44 行（A27/B16/J1）→ 现 65 行，整轮新增 **21** 次（`-e` A1+B1+K2、`-f` A1+B1+K2、最终一跑 13），文档写「本轮 mock 新发送 13 次（A 29→33、…K 4→6…）」只统计了最终一跑。修：在第八轮段落补一句「中间还有一次只跑 A 的重跑 `proj-1a288439b90-f`（K 页全新，a/c），它留下 4 个气泡使最终跑的 K 页从 e 起；下表 13 次只统计最终六场景那一跑，整轮共 21 次（44→65）」。

2. **（低，文档事实）「B2 的 N 页」张冠李戴** — `VERIFICATION.md:1203` 写「全新页是 a / c（B2 的 N 页与新开的 J / M / L 页都是从 `a` 起）」：N（`?tag=N&reply=2-{seq}`）是 **B1** 的评审账号（`2-a`/`2-c`），B2 用 L（`?reply=1`，无 `{seq}`）；M（`?reply=11`）也没有 `{seq}`，只有 J 有字母（`2-a`）。修：改成「B1 的 N 页（a/c）与新开的 J 页（`2-a`）从 a 起；L/M 是固定回复无字母」。

3. **（低，文档事实）单候选候选块只举了 B1 的 `#15`** — `VERIFICATION.md:1198` 写「B1/B2 单候选 → `1. [bot-1a287a847d3-0] [A] echo:… #15`」；实录里 B1（N）是 `#15`，B2（L）是 `#17`（B2 表格行自己写的就是 `#17`）。修：写成「B1 `#15` / B2 `#17`」。

4. **（低，文档事实）缺口列表对「多个数字」的覆盖说法不成立** — `VERIFICATION.md:1219` 写「评审回复里出现多个数字（如 `1 或 2` 取首个连续数字）只在单测与 `2-a`/`11` 的首段解析中间接覆盖」。实际 `p7_kinds::judge_bot_picks_a_candidate_by_number` 只喂了 `"2"` / `"选 1"` / `"都不错"` 三种回复（`:691` / `:724` / `:768`），没有任何「多个独立数字」用例；`2-a` 测的是「数字后遇非数字截断」，`11` 测的是两位数累加，都不是「多个数字取首个」。修：改成「回复里出现多个独立数字（如 `1 或 2`）单测与真壳都没有覆盖」，或补一条 `parse_choice` 单测。

5. **（低，脚本无断言）`run16_judge_abnormal.mjs` 恒退出 0、等待循环不校验结束** — `scenario()` 的循环（`:91-97`）60s 到点即退出，不检查 `snap.busy === false` / `status` 是否真的终态，随后照常读 `final` 并进入下一场景（若上一场景未结束，C 场景会去禁用 J，后续状态互相污染）；也没有任何期望断言（A/B1/C `failed`、B2/D1/D2 `completed`、`runs.judge.attempt`、`error` 含 `did not name a candidate number (1..=1): "2-c"` / `is disabled`、`choice`/`out`、artifacts 名单）。若 `#wb-start` 静默无效，会等 60s 后打印 `status:"idle"` 仍退出 0。另：脚本中段抛异常时不会写 `run16.out`（旧文件留着会被误当本次结果）。本次实跑 `run16.out` 与盘面三方互证，无假阳性。修：循环后 `if (snap.busy || !snap.status || ["idle","running"].includes(snap.status)) throw new Error("run did not finish");`，每场景加期望断言；并在脚本开头先写一次 `run16.out` 或挂 `process.on("exit")`。

6. **（极低，注释）`mock_muse.py:14-15` docstring 说「a, b, c… by send count」与实现不符** — `add()` 对 user / assistant 各 `seq += 1`，回复取 `seq - 1`，所以是**按气泡数**、每次发送前进 2 个字母（a → c → e…），不是按发送次数 a/b/c；`VERIFICATION` 里写的 a/c、e/g 是对的。修：docstring 改为 "by bubble count (two bubbles per send → a, c, e…)”。

7. **（极低，推断当结论）「真实站点每次回复不会逐字重复」未验证** — `VERIFICATION.md:1208` 用这句把 baseline 问题限定在 mock 侧。实际 mock 撞上是因为 `is_muse_host` 为 false 跳过了 `open_new_side_chat`（`bot_cmds.rs:306`），真实站点每轮会新建侧聊，baseline 是否为空、旧气泡是否留在 DOM 里都没测过；反过来 `merge_judge` 的 roleCard 就是「只回复一个数字」，重试时两次都回 `2` 恰是最可能的情形。修：把那句改成「真实站点上 `open_new_side_chat` 之后的 baseline 行为未验证；judge 被要求只回一个数字，重试逐字相同并非不可能」。

无阻断问题；本轮只改了 `REVIEW.md`（第一行 reviewed-by 注释 + 本节追加），未触碰任何源码 / 测试 / `VERIFICATION.md` / `rust/README.md` / 仓外脚本 / 盘面，未 commit、未 checkout、未 stash；改完后 `git status --short`：` M REVIEW.md`、` M VERIFICATION.md`、` M rust/README.md`。

### 主线程处理（rev19 之后，commit 前）

- **nit 1（已修）** — VERIFICATION 第八轮：把「本轮 mock 新发送 13 次」改成「本轮（最终这一跑）13 次」，并补整轮 21 次（44→65）的来源（首跑 `proj-1a2883f5d18-e` 4 次 + 中间重跑 `proj-1a288439b90-f` 4 次 + 最终 13 次）；写明 `-f` 那次 A 场景（`not-a-number-a` / `not-a-number-c`、20.2s、failed、judge attempt 2）就是留下 K 页气泡、使最终跑字母从 e 起的「上一跑」。
- **nit 2（已修）** — VERIFICATION 第八轮候选字母句改成：K 页 `e`/`g`（中间重跑 `a`/`c`）、B1 的 N 页从 `2-a` 起、J 页从 `2-a` 起、L / M 是固定回复无字母（删掉「B2 的 N 页」）。
- **nit 3（已修）** — 单候选候选块写成「B1（N）`… #15`、B2（L）`… #17`」。
- **nit 4（已修措辞，未补单测）** — 缺口句改成「评审回复里出现多个数字（如 `1 或 2` 取首个连续数字）真壳没实测（`p7_kinds` 只喂 `"2"` / `"选 1"` / `"都不错"`，真壳喂过 `2-a` / `2-c` / `11` / `1`）」；没有新增 `parse_choice` 单测。
- **nit 6（已修）** — `verify-shell/mock_muse.py` docstring 改成「by the page's bubble counter: both the user and the assistant bubble bump `seq`, so consecutive sends give a, c, e…」。
- **nit 7（已修）** — baseline 那句改成「重试或复读场景下会退化成 240s 超时（真实站点上的复现未验证；mock 撞上是因为非 muse host 跳过了 `open_new_side_chat`，`judge` 又被要求只回一个数字）」。
- **nit 5（未修，留 nit）** — `run16_judge_abnormal.mjs` 仍无期望断言、恒退出 0，等待循环 60s 到点不校验终态，中段异常不写 `run16.out`；本次实跑六场景 `busy:false` + 终态 + 盘面 + `run16.out` 四方吻合，无假阳性。

（此段由主线程在复审后追加；只改了 `REVIEW.md` 这一段 + 上文列出的 `VERIFICATION.md` 与仓外 `verify-shell/mock_muse.py` docstring。）

## § rev20 — P8.8 断言化复跑（run16 期望断言 + 退出码 + 重启壳）复审

**结论：PASS with non-blocking findings**（0 阻断；4 条非阻断：D1 的 judge-1.md 只断言前缀未带正则、VERIFICATION 把 `error` 子串匹配写成「前缀」、三份 stdout 未落盘 EXIT 行、README「first run」的 13 次与三跑 (1) 的 9 次易混）

### 范围

HEAD `05ecb6d`（P8.8，2026-12-18 16:38:37 +0800）。`git status --short`：` M VERIFICATION.md`、` M rust/README.md`；`git diff --numstat` 36/7、21/4，`git diff --check` 干净；两文件均为整文件 CRLF（VERIFICATION 149227B、CRLF 1272 / LF 1272；README 60609B、CRLF 727 / LF 727），无混用行尾、无整文件行尾改动。产品源码 / 测试零 diff；`rust/target/debug/musedesk-desktop.exe` mtime `2026-12-18 15:42:09`（LastWriteTime 15:42:09.638）→ **未重编**属实。仓外 `verify-shell/`：`run16_judge_abnormal.mjs` 16:48:01、`run16.out` 16:49:06（22 行）、`mock_muse.py` 16:38:20（docstring 已改成 bubble counter 表述，`add()` 对 user/assistant 各 `seq += 1`、回复取 `seq - 1`，每次发送前进 2 个字母 a/c/e…，与文档一致；仓外文件无版本基线，不能 diff，只能核当前实现）；`/tmp/run16_stdout.txt` 16:45:23（13 行）、`/tmp/run16_stdout2.txt` 16:47:37（22 行）、`/tmp/run16_stdout3.txt` 16:49:06（22 行）仍在。

**独立执行**（未重跑 `run16`、未改任何代码/文档/盘面/进程）：

- `git status --short` / `git diff --numstat` / `git diff` / `git diff --check`；Python 统计两文件字节与 CRLF/LF/CR 计数。
- 通读 `run16_judge_abnormal.mjs` 全文（360 行）与 `run16.out`（22 行），对照六个 `exp*` 与 `verify()` / `scenario()` / 顶层 try-catch-finally；`cmp /tmp/run16_stdout3.txt verify-shell/run16.out` → **字节相同**。
- 盘面：`%APPDATA%/com.musedesk.rust/workspace/projects/` 下逐目录读 `project.json` / `state.json`（如有）/ `events.jsonl` 逐行 / `artifacts/` 文件内容（13 个目录：`-18`、`-0..-5`、`-6..-b`；另复核旧的 `-10..-15` 与第 1 跑 `-16` / `-17` / `-18`）。
- `/tmp/run16_stdout.txt` / `stdout2` / `stdout3` 全文（utf-8 无乱码）核对 FATAL / FAILURES / 末行；检索 `EXIT`。
- `verify-shell/events.jsonl`：`wc -l` = 100，按 tag 计数；逐行看第 66–74 / 75–87 / 88–100 行（三跑增量）。
- 环境：系统进程/端口查询与 `Get-Item` 文件时间，Python 读 `DevToolsActivePort` 原始字节（`b'63857\n/devtools/browser/3c38d437-...'`）。
- 源码：读 `rust/apps/desktop/src/bot_cmds.rs:180-230`（`project_artifacts`）与 `:281-395`（`run_prompt_in_webview` baseline、`account_turn_lock`、`WebviewRunner`）。

### 盘面 / 证据逐项核对（PASS）

| 项 | 盘上事实 | 与文档 |
|---|---|---|
| 第 1 跑 A `proj-1a288525f74-16` | `failed`、dispatches 5、16 events、judge failed/2、`not-a-number-k`、`judge-1.md`=`not-a-number-i`、`judge-2.md`=`not-a-number-k`；stdout1 无 A 的 FAILURES 项 → A 通过 | 一致 |
| 第 1 跑 B1 `proj-1a28852aac6-17` | `failed`、dispatches 4、14 events、judge failed/2、error `…(1..=1): "2-g"`、`judge-1.md`=`2-e`、`judge-2.md`=`2-g`；stdout1 FAILURES 4 条全是字面量 `2-e/2-g vs 2-a/2-c`（error/retrying/judge-1/judge-2） | 一致（`2-e`/`2-g` 对 `2-a`/`2-c`） |
| 第 1 跑 B2 卡住 `proj-1a28852e3e6-18` | `project.json` `status=idle`、`dispatches=0`；**无 `state.json`**；`events.jsonl` 8 行，末行 `node.dispatched`（到 judge 派发为止）；`artifacts/` 只有 `pool-bot-1a287a847d3-0-1.md`（无 `judge-1.md`）；stdout1 末段 `FATAL Error: [B2-single-ok] run did not reach a terminal state in 60s (last={"busy":true,"status":"idle"})` + `FAILURES [...]` | 一致 |
| 第 1 跑 prep URL | stdout1 prep：`L …?tag=L&reply=1`、`M …?tag=M&reply=11`（固定回复）；K/N/J 已带 `{seq}` | 一致（首跑 L/M 固定） |
| 第 2 跑 `-0..-5` | `-0` A `failed`/5/16 events/judge a→c；`-1` B1 `failed`/4/14 events/`2-a`→`2-c`；`-2` B2 `completed`/4/**14 events**/judge-1=`1-a`/`scores[0].botId=bot-1a287a847d3-0`/`out-1.md`=`[A] echo:… #5`；`-3` C `failed`/4/13 events/judge failed/1 `is disabled`/无 `node.retrying`/artifacts 仅 2 份 pool；`-4` D1 `completed`/3/10 events/`2-a`/`out-1.md`=`b`/scores 11 项首项 botId=`""`；`-5` D2 `completed`/3/10 events/`11-a`/`out-1.md`=`k`/scores 11 项首项 `""` | 一致（名字 `真壳-judge-<label>-…` 对号） |
| 第 2 跑 stdout2 | 22 行，无 FATAL，末行唯一 `FAILURES ["[B2-single-ok] events 14 != 13"]`；六场景均跑完（6 个项目都在盘上） | 一致 |
| 第 3 跑 `-6..-b` | `-6` A `failed`/5/16 events/`not-a-number-e`→`g`；`-7` B1 `failed`/4/14/`2-e`→`2-g`；`-8` B2 `completed`/4/**14**/`1-c`/scores[0].botId`bot-1a287a847d3-0`；`-9` C `failed`/4/13/judge attempt 1 `is disabled`/无 retrying/仅 pool 产物；`-a` D1 `completed`/3/10/`2-c`/out `b`/scores 11 首项 `""`；`-b` D2 `completed`/3/10/`11-c`/out `k`/scores 11 首项 `""` | 一致 |
| 第 3 跑 stdout3 / `run16.out` | 22 行；第 14 行 `restored J: {"id":"bot-1a28808fb6d-0","enabled":true}`；末行 `ASSERTIONS all passed`；`elapsedMs` 19025 / 14237 / 9664 / 9722 / 5273 / 5242；**与 `run16.out` 字节相同** | 一致（19.0/14.2/9.7/9.7/5.3/5.2s） |
| B2 events 数 | `-2`、`-8` 的 `events.jsonl` 均 **14 行**（旧项目 `-12` 也是 14 行）；构成 `project.started` 1 + in 2 + pool 4 + judge 3 + out 3 + `project.completed` 1 = 14 | 14 正确；旧 13 为误记 |
| mock `events.jsonl` | 100 行；tag 计数 A 44 / B 25 / J 4 / K 12 / N 8 / L 4 / M 3 | 一致 |
| 三跑增量 | 第 66–74 行（9）：A,B,K,K,A,N,N,A,L = A 场景 4 + B1 3 + B2（pool A 1 + L 1）2；第 75–87 行（13）：A,B,K,K,A,N,N,A,L,A,B,J,M = 六场景 13；第 88–100 行（13）同构；相对 65 行增量 A+11/B+5/J+2/K+6/N+6/L+3/M+2 = 35 | 一致（9+13+13=35，65→100） |
| 环境 | `musedesk-desktop.exe` PID **37356**（StartTime 16:46:18，路径 `rust\target\debug\musedesk-desktop.exe`）；`DevToolsActivePort` 首行 **63857**（监听 63857 → PID 1240 `msedgewebview2`，16:46:19 启动）；8765 监听 PID **6912** `python`（16:25:21 启动）；exe mtime **15:42:09** | 一致 |

### 逐项核对

1. **工作区与 diff 规模（PASS）** — 仅 `VERIFICATION.md`（+36/-7）与 `rust/README.md`（+21/-4）有改动；两文件均为纯 CRLF，无行尾漂移、无整文件重写；diff 内容与要求一致：VERIFICATION 改 L/M 账号行为 `-{seq}`、B2 行 13→14 events、新增「断言化复跑」段（三跑记录）、缺口两条更新（`merge_judge` 已跑面与 baseline 复现 L）；README 改 Eighth pass 的 B2 14 events、L/M `{seq}`、新增断言化复跑段。

2. **脚本 `verify()` 断言覆盖与退出码（PASS；细节见发现 1/2）** — 六个 `exp*` 与 `verify()` 逐项核对：`f.errs` 为空（`Array.isArray && length===0`）；`status` / `dispatches` / `events.length`；`runs.judge[0..3]` 的 state / attempt / error 含 `errIncludes` / choice（A/B1/C 无）/ out（D1/D2 精确 `"b"` / `"k"`，B2 用 `outPrefix:"[A] echo:"`）/ scoresLen / scores[0].botId（B2 用 `"BOT_A"` 解析为 prep 的 `botA`，D1/D2 显式 `""`）；`runs.out[0]` state；`node.retrying` none/has 与文本；`eventTypes`；`artifacts` 必含（前缀匹配 `judge-1.md`/`judge-2.md`/`out-1.md`/`pool-bot-`）与 C 的 `/^judge-/`、`/^out-/` 禁有；`texts` 精确或 `{prefix, re}`；`textsDiffer`（A/B1）。退出路径：`check` 推 `failures`，顶层 catch 把异常推入 `failures` 并打 `FATAL`，`finally` 有失败打 `FAILURES` 并 `process.exitCode = 1`，无失败打 `ASSERTIONS all passed`；日志每行 `process.stdout.write` + `fs.appendFileSync(outPath, s + "\n")`，开头 `writeFileSync(outPath, "")` 清空。无未初始化变量：`let botA…` 在模块顶层第 138 行、早于第 347 行顶层 `await main()` 执行，`botA` 在 `prep` 后（第 235 行）赋值，六个 `scenario()` 都在其后调用，无 TDZ 问题；`verify()` 中 `botA` 仅 B2 分支用到。无吞错：页面内 `tryInv` 捕获的 invoke 错误写入 `final.errs` 并被断言为空；`main()` 内异常统上传顶层 catch；C 的 `finally` 仍执行恢复并 `check(restored.enabled===true)`，恢复本身抛错也会上传。`scenario()` 终态校验不会假阳性/假阴性：`#wb-start` 点击前检查存在且 `!disabled`，返回非 `"ok"` 即 throw；循环条件是 `!snap.busy && snap.status && snap.status !== "idle" && snap.status !== "running"`，点击后初始 `busy:true/idle` 或尚未置 busy 的 `idle` 都不会 break，60s 到点仍未终态则 `throw new Error("… run did not reach a terminal state in 60s (last=…)")`；`status` 为空（invoke 失败）也不会 break。`verify()` 在 `scenario()` 内调用，断言失败只记录不中断后续场景（第 2 跑盘上六个项目都生成可证），异常才中断并由顶层 `FATAL` 退出 1（第 1 跑 stdout1 可证）。

3. **盘面三跑与文档项目 id ↔ 名称 ↔ 结果（PASS）** — 见上表：`-18` / `-0..-5` / `-6..-b` 的 `project.json` 名称分别带 A/B1/B2/C/D1/D2 标签，`status` / `dispatches` / `events.jsonl` 行数 / `state.json` 的 judge state-attempt-error-output / `artifacts` 及内容与 VERIFICATION 第 2/3 跑列表逐项一致；A、B1 的 `judge-1.md` ≠ `judge-2.md`（a/c、e/g、2-a/2-c、2-e/2-g）成立；C 无 `judge-*`/`out-*` 产物且 `attempt=1` 无 `node.retrying`；B2 的 `judge-1.md` 匹配 `^1-[a-z]$`（1-a / 1-c）、`scores[0].botId=bot-1a287a847d3-0`；D1 匹配 `^2-[a-z]$`（2-a / 2-c）、`out-1.md=b`；D2 匹配 `^11-[a-z]$`（11-a / 11-c）、`out-1.md=k`；D1/D2 `scores[0].botId` 为空串。B2 的 events 行数在 `-2`、`-8` 及旧 `-12` 上均为 14。

4. **mock 计数（PASS）** — 见上表：100 行、A44/B25/J4/K12/N8/L4/M3 与文档终值一致；三跑切片 9 + 13 + 13 与场景 turn 数逐项吻合（第 1 跑 B2 卡住前已发 pool A 1 + L 1，合计 9，并非 0）；65→100 增量按 tag 与 65 行基线（A33/B20/J2/K6/N2/L1/M1）相加吻合。

5. **运行环境（PASS）** — 当前壳 PID 37356、CDP 63857、mock 8765/PID 6912、exe mtime 15:42:09 全部与文档一致（详见上表）。旧壳 PID 27904 / CDP 64598 已退出，无法在当前环境直接复核，但第 1 跑 stdout1 的 L/M 固定 URL、60s FATAL 堆栈、`-16/-17/-18` 三个新项目与重启后新壳 16:46:18 启动的时间线互相吻合。三份 stdout 文件内容分别为：stdout1 13 行，结尾 `FATAL Error: [B2-single-ok] run did not reach a terminal state in 60s…` + `FAILURES [...]`（含 B1 4 条字面量断言 + fatal）；stdout2 22 行，结尾唯一 `FAILURES ["[B2-single-ok] events 14 != 13"]`；stdout3 22 行，末行 `ASSERTIONS all passed`，与 `run16.out` 字节相同。**三份文件均不含独立 `EXIT=` 行**（见发现 3）。

6. **源码侧陈述（PASS）** — `bot_cmds.rs:314` `let baseline = last_reply(&win).await.unwrap_or_default();`、`:325` `if current.is_empty() || current == baseline { stable = 0 }`，行号与文本比较逻辑仍成立；`project_artifacts`（`:200-230`）返回 `Result<Vec<ArtifactInfo>, String>`，`ArtifactInfo { name, bytes, modified_ms }`（camelCase 序列化），目录不存在返回 `Ok(Vec::new())`，脚本 `info.map(a => a.name)` 取值方式成立；`account_turn_lock`（`:364-372`）是进程内 `static LOCKS` 的 `std::sync::Mutex`，`WebviewRunner::run` 在阻塞线程持锁到 `run_prompt_in_webview` 返回（`:389-393`），旧壳被 `taskkill` 后进程内锁随进程消失，新壳 PID 37356 重新建立锁表，因此重启后不再卡在 L 的旧 turn 上，与「旧壳 kill 释放 lock」的陈述一致。

7. **文档自洽 / 旧数 / 错别字（PASS，措辞类见发现 2/4）** — VERIFICATION 第八轮首跑表 B2 行已由 13 改为 **14 events**，与盘上 `-12` 的 14 行一致；VERIFICATION 断言化复跑段与第 2 跑 stdout2 的唯一失败 `events 14 != 13`、盘上 14 行一致；README 中 B2 行已是 `14 events`，未再残留旧的 B2 `13 events`（仅保留历史失败信息 ``events 14 != 13`` 字面量）；两文件对三跑项目 id（`-0..-5`、`-6..-b`）、状态、耗时、mock 终值的记述一致。VERIFICATION 第八轮里「本轮（最终这一跑）mock 新发送 13 次」是 P8.8 断言化前那一跑的发送数，与 run16 三跑新增 35 次不冲突（同一节末新段已写明 65→100）。

**REV19 旧误记更正**：`REVIEW.md` §rev19 表中 B2 `proj-1a28846d191-12` 写的 `4 dispatches / **13 events**` 中的 **13 events 属旧误记**；盘上该目录 `events.jsonl` 实为 **14 行**（`project.started` 1 + in 2 + pool 4 + judge 3 + out 3 + `project.completed` 1），与本轮 `-2` / `-8` B2 的 14 行以及 VERIFICATION / README 已修正值一致。此处仅作更正，不回改 §rev19 原文。

### 非阻断发现

1. **（低，测试断言覆盖）`expD1` 的 `judge-1.md` 只断言 `{ prefix: "2-" }`，未带 `^2-[a-z]$` 正则** — 与 `expB1` / `expD2` 的 `{ prefix, re }` 不一致，D1 的 judge 回复若变成 `2-随意后缀` 仍会通过；文档「文本精确或 `{prefix, re}`（`^2-[a-z]$` / `^1-[a-z]$` / `^11-[a-z]$`）」及 README「expectations became prefix + `^<n>-[a-z]$`」因此略超实际。盘上 `-4`/`-a` 的 `2-a`/`2-c` 都满足正则，无实质影响。修：`expD1.texts["judge-1.md"] = { prefix: "2-", re: "^2-[a-z]$" }`（或把文档措辞改成 D1 仅前缀）。

2. **（极低，文档用词）VERIFICATION 断言段写「`error` 含指定前缀」，脚本实际用 `String(j[2] || "").includes(errIncludes)` 做子串匹配** — `errIncludes` 的值（如 `did not name…`）位于完整 error 的中段（前面还有 `merge_judge judge: judge bot <id> `），并非前缀；代码行为正确且更宽松，但措辞与实现不符。修：改为「`error` 含指定子串」。

3. **（低，证据留档）三份 `/tmp/run16_stdout*.txt` 均无 `EXIT=` 行** — 文档写 `EXIT=1`（第 1/2 跑）与 `EXIT=0`（第 3 跑），但文件里只有 `FAILURES` / `ASSERTIONS all passed`，退出码只能由脚本 `failures.length → process.exitCode = 1` / 否则 0 的代码路径推断；推断结果与文档一致（run1 有 `FATAL`+`FAILURES`、run2 有 `FAILURES`、run3 有 `ASSERTIONS all passed`），但缺少直接落盘的退出码证据。修：外层捕获时追加 `echo "EXIT=$?" >> /tmp/run16_stdoutN.txt`（脚本本身也可在 `log` 末尾打印 exitCode），或在文档注明 EXIT 来自外层 `$?`。

4. **（极低，文档措辞）`rust/README.md:660` "13 new mock sends in the first run" 与后文三跑枚举的 "(1)" 易混** — 下文 "(1) on the P8.8 shell" 实际只发 9 次（A 4 + B1 3 + B2 2，B2 卡住），13 次是断言化重写之前的 P8.8 六场景首跑；两处 "first run" 指代不同对象，易被读成 13 vs 9 矛盾。修：改成 "in the pre-assertion six-scenario pass"（或 "in the original P8.8 pass"）。

无阻断问题；本轮只改了 `REVIEW.md`（第一行 reviewed-by 注释 + 本节追加），未触碰任何源码 / 测试 / `VERIFICATION.md` / `rust/README.md` / 仓外脚本 / 盘面，未 commit、未 checkout/stash、未重启进程、未重跑 `run16`；改完后 `git status --short`：` M REVIEW.md`、` M VERIFICATION.md`、` M rust/README.md`。

### 主线程处理（rev20 之后，commit 前）

- **nit 1（已修 + 复跑）** — `expD1.texts["judge-1.md"]` 补 `re: "^2-[a-z]$"`（与 B1 / D2 一致）；为对齐证据把 `EXIT <0|1>` 也打印进日志，然后**第 4 跑**复测：`proj-1a2886119bb-c`(A)、`proj-1a2886164f1-d`(B1)、`proj-1a288619dd5-e`(B2)、`proj-1a28861c3ea-f`(C)、`proj-1a28861e99f-10`(D1)、`proj-1a28861fd3f-11`(D2) → `SHELL_EXIT=0`，stdout 末两行 `ASSERTIONS all passed` / `EXIT 0`，`run16.out` 23 行（末行 `EXIT 0`）；mock 该跑 +13，`events.jsonl` 100 → 113 行（终值 A 48 / B 27 / J 5 / K 14 / N 10 / L 5 / M 4）。VERIFICATION / README 已补第 4 跑。
- **nit 2（已修）** — VERIFICATION 断言段「`error` 含指定前缀」→「含指定子串（`.includes()`）」。
- **nit 3（已修一部分）** — 前几跑的退出码仍只能由 shell `$?` 观察（stdout 文件未含 EXIT 行，REVIEW 里如实保留）；从第 4 跑起末尾打 `EXIT <0|1>` 且 `EXIT 0` 已在 `run16.out` 落盘，VERIFICATION 注明「第 4 跑起落进日志」。
- **nit 4（已修）** — `rust/README.md` 的 "13 new mock sends in the first run" → "in the pre-assertion six-scenario run"（避免与后文三跑里的 "(1)"＝9 次混淆）。

（此段由主线程在复审后追加；只改了 `REVIEW.md` 这一段 + 上文列出的 `VERIFICATION.md` / `rust/README.md` / 仓外 `verify-shell/run16_judge_abnormal.mjs`（D1 re、EXIT 行）。）

## § rev21 — P8.8c 场景 E（unknown judge bot 真壳）复审

**结论：PASS with non-blocking findings**（0 阻断；2 条低 + 1 条极低：`run16.out` 实为 26 行而两处文档写 25；`rust/README.md` 第四轮段仍以现在时说 unknown judge bot / disabled judge / 单候选 / >9 候选「unit-only / not covered anywhere」；`VERIFICATION.md` 第 5 跑括号「ghost 不在成员里、也不在 `judge_bot_id` 之外」措辞不通）

### 范围

HEAD `c6582e5`（P8.8b，2026-12-18 17:01:59 +0800）。`git status --short`：` M VERIFICATION.md`、` M rust/README.md`；`git diff --numstat`：`11/1 VERIFICATION.md`、`10/4 rust/README.md`；`git diff --check` 无输出（exit 0）。两文档均为纯 CRLF、无行尾漂移：`VERIFICATION.md` 151850 B、CRLF 1286 / LF 1286 / CR 1286；`rust/README.md` 61422 B、CRLF 736 / LF 736 / CR 736。diff 仅：VERIFICATION 加 E 表行（`proj-1a28867f6dd-18`）+「第 5 跑」段（9 行）+ 缺口句改 unknown judge bot 已覆盖；README 第八轮 Eighth pass 段加 E 段 + Next 缺口段删 `an unknown judgeBotId (unit-only)` 并把 unknown `judgeBotId` 列入已跑面。产品源码 / 测试零 diff；`rust/target/debug/musedesk-desktop.exe` LastWriteTime **2026-12-18 15:42:09**（Length 15130624）→ **未重编**属实。仓外 `verify-shell/`：`run16_judge_abnormal.mjs` 17:06:07（22175 B）、`run16.out` 17:07:34（18645 B）、`events.jsonl` 17:07:29（104592 B）、`mock_muse.py` 16:38:20（5949 B）。

**独立执行清单**（未重跑 `run16`、未改产品源码 / 测试 / 文档 / 盘面）：

- `git status --short` / `git diff --numstat` / `git diff --check` / `git diff` 两文档全文；Python 统计字节与 CR/LF 计数。
- 通读 `verify-shell/run16_judge_abnormal.mjs` 全文（头部注释、`ghostJudge` / 六个 `exp*` / `expE`、`verify()`、`scenario()`、C 的 `finally` 恢复、`SUMMARY`、顶层 try-catch-finally 与 `EXIT`）；`run16.out` 逐行编号（26 行）；`events.jsonl` 按 tag 计数。
- 盘面 7 个项目目录（`project.json` / `state.json` / `events.jsonl` 类型序列与行数 / `artifacts/` 名单与文本内容）。
- `executor.rs:100-126`（`NodeFail`）、`:855-862`（`judge_bot_id`）、`:894-976`（`run_judge`）对照 error 文案与 attempt/重试语义。
- `grep` 两文档旧表述与行数（`unit-only` / `25 行` / `25 lines` / `unknown judge` / `9.6s`）。
- PowerShell：exe `LastWriteTime`、PID 37356 与命令行、监听端口 63857 / 8765 属主与启动时间。

### 盘面 / 证据逐项核对（PASS）

| 项 | 盘上 / 日志事实 | 与文档 |
|---|---|---|
| 第 5 跑 A `proj-1a28866fef5-12` | `failed`、dispatches 5、16 events、`elapsedMs` 19223（19.2s）、`judge` failed/attempt 2、**有** `node.retrying`、error `…(1..=2): "not-a-number-o"`、`judge-1.md`=`not-a-number-m`、`judge-2.md`=`not-a-number-o`、`out` skipped | 一致 |
| B1 `proj-1a288674ae8-13` | `failed`、4、14 events、14310ms（14.3s）、`judge` failed/attempt 2、error `…(1..=1): "2-o"`、`judge-1.md`=`2-m`、`judge-2.md`=`2-o`、`out` skipped | 一致 |
| B2 `proj-1a288678356-14` | `completed`、4、14 events、9601ms（9.6s）、`judge` done/attempt 1、`choice:1`、`out`=`[A] echo:… #29`、`scores` 1 项 `botId=bot-1a287a847d3-0`、`judge-1.md`=`1-g`、`out-1.md`=`[A]… #29` | 一致 |
| C `proj-1a28867a9af-15` | `failed`、4、13 events、9589ms（9.6s）、`judge` failed/attempt 1、error `… is disabled`、无 `node.retrying`、`out` skipped、artifacts 仅 2 份 `pool-bot-*`（无 `judge-*` / `out-*`） | 一致 |
| D1 `proj-1a28867cf9a-16` | `completed`、3、10 events、4902ms（4.9s）、`judge` done/attempt 1、`choice:2`、`out`=`b`、`scores` 11 项 `botId=""`、`judge-1.md`=`2-g`、`out-1.md`=`b` | 一致 |
| D2 `proj-1a28867e31f-17` | `completed`、3、10 events、4961ms（5.0s）、`judge` done/attempt 1、`choice:11`、`out`=`k`、`scores` 11 项 `botId=""`、`judge-1.md`=`11-g`、`out-1.md`=`k` | 一致 |
| **E `proj-1a28867f6dd-18`** | `failed`、dispatches **4**、13 events、`elapsedMs` 9589（9.6s）；`state.json` `runs.judge={"state":"failed","attempt":1,"error":"merge_judge judge: unknown judge bot bot-does-not-exist","output":null}`、`runs.out={"state":"skipped","attempt":0,null,null}`、无 `node.retrying`；events 序列 `project.started` / dispatched+completed(in) / pool 6（dispatched+artifact×2+pool_worker×2+completed）/ dispatched(judge)+`node.failed` / `node.skipped` / `project.failed`；artifacts 仅 `pool-bot-1a287a847d3-0-1.md`(#33) 与 `pool-bot-1a287a8483a-1-1.md`(#17)，无 `judge-*.md` / `out-*.md` | E 行 + 第 5 跑段一致（措辞见发现 3） |
| 脚本 `expE` / `ghostJudge` | `const ghostJudge = "bot-does-not-exist"` 在 `// ---- expectations ----` 段首（`expA` 之前），无 TDZ；`expE` = status failed / dispatches 4 / events 13 / judge failed-attempt1-error 含 `unknown judge bot ${ghostJudge}` / retrying none / outState skipped / eventTypes 3 项 / artifactsHas `pool-bot-` / artifactsNone `/^judge-/` 与 `/^out-/`；scenario E 在 D2 之后，`memberBotIds=[botA,botB]`、graph `in → pool{A,B} → judge{judgeBotId: ghostJudge} → out`；SUMMARY 含 E `{pid,status,dispatches,judge,attempt,err}` | 一致 |
| `run16.out` | **26 行**（1 prep + 7×3 场景日志 + 第 14 行 `restored J` + 第 24 行 `SUMMARY`（含 E）+ 第 25 行 `ASSERTIONS all passed` + 第 26 行 `EXIT 0`） | 行数两处写 25（发现 1） |
| mock `events.jsonl` | 128 行；tag 计数 **A 53 / B 30 / J 6 / K 16 / N 12 / L 6 / M 5**；相对第 4 跑 113 行 +15：A+5 / B+3 / K+2 / N+2 / L+1 / M+1 / J+1，与七场景 webview turn 数吻合（A: A,B,K×2；B1: A,N×2；B2: A,L；C: A,B；D1: J；D2: M；E: A,B） | 一致 |
| 环境 | `musedesk-desktop.exe` LastWriteTime 2026-12-18 15:42:09；PID **37356**（StartTime / CreationDate 2026-12-18 16:46:18，路径 `E:\第二电脑\Muse desk\muse-desk\rust\target\debug\musedesk-desktop.exe`）；TCP 63857 → PID 1240、TCP 8765 → PID 6912（`python`，StartTime 16:25:21） | 一致 |

### 逐项核对

1. **工作区与 diff 范围（PASS；行数见发现 1/2）** — 只有 `VERIFICATION.md`（+11/-1）与 `rust/README.md`（+10/-4）有改动，无源码 / 测试 / 仓外文件入库改动；`git diff --check` 干净；两文件纯 CRLF（CRLF==LF==CR）、字节数无整文件行尾重写；diff 内容与要求逐段一致：VERIFICATION 新增 E 表行、第 5 跑 9 行（含七项目 id、expE 字段、E 盘上值与 mock +15/113→128）、缺口句把 unknown judge bot 从「仍缺」移到第 5 跑已跑面；README 第八轮加 E 段（attempt 1、无 retrying、4 dispatches、13 events、only two `pool-bot-*`、七场景 id 范围、mock 113→128）、Next 段删除 `an unknown judgeBotId (unit-only)` 并把 unknown `judgeBotId` 列入第八轮已跑面。

2. **脚本结构与无 TDZ（PASS）** — `ghostJudge` 声明早于 `expE` 与 `scenario("E-unknown-judge", …)`；`botA…botN` 为顶层 `let`（第 ~138 行）、`main()` 在第 ~347 行顶层 `await`，`botA/botB` 在 prep 后赋值、七场景均在其后调用，无 TDZ；`verify(label, final, exp)` 对 `expE` 的每条字段都有对应断言路径（`errIncludes` 用 `.includes()`；`retrying:"none"` 检查无 `node.retrying`；`artifactsNone` 用正则禁 `^judge-` / `^out-`；`artifactsHas` 用 `startsWith("pool-bot-")`）；`scenario()` 点 `#wb-start` 前检查存在且未 disabled、60s 未终态即 throw，`verify()` 不吞错；C 的 `finally` 仍恢复并断言 `J.enabled === true`（run16.out 第 14 行 `restored J: {"id":"bot-1a28808fb6d-0","enabled":true}`）；日志开头清空 `run16.out`、每行 append、末尾 `EXIT <0|1>` 与 `process.exitCode` 一致（本次末两行 `ASSERTIONS all passed` / `EXIT 0`）；头部注释已加 E 三行。

3. **盘面七项目（PASS）** — 7 个 id 全在盘上且 `project.json.name` 为 `真壳-judge-<label>-<ts>`；`status` / `dispatches` / `events.jsonl` 行数 / `state.json` 的 `runs` / `artifacts` 名单与内容逐项见上表；E 与文档描述完全吻合：`failed` / 4 dispatches（in 1 + pool 1 + 池额外 worker 1 + judge 1；pool `planned=2` → `Fanout extra=1`）/ 13 events / judge attempt 1 无 `node.retrying` / error 文案逐字一致 / `out` skipped / 仅 2 份 `pool-bot-*` 且无 `judge-*`、`out-*`；`state.json` 存在（非首跑卡住的 `idle` 缺文件态）。

4. **mock 计数（PASS）** — `verify-shell/events.jsonl` `wc -l` = 128；按 tag 解析 A 53 / B 30 / J 6 / K 16 / N 12 / L 6 / M 5，与文档终值逐项相等；+15 拆分与七场景调用次数吻合；run16.out `SUMMARY` 的 E 项（pid `proj-1a28867f6dd-18`、failed、dispatches 4、judge failed、attempt 1、err 同串）与盘面一致。

5. **源码语义（PASS）** — `executor.rs:909-917`：`judge_bot_id(node_id)`（读 `config.judgeBotId` / `judge_bot_id`，trim 去空）得 `"bot-does-not-exist"`，在 `self.bots` 找不到 → `NodeFail::config(format!("merge_judge {node_id}: unknown judge bot {bid}"))`；`NodeFail::config`（`:116-121`）`retryable: false` → reducer 直接 `Failed`，`attempt` 保持 1、不发 `node.retrying`、下游 `out` → `Skipped`；与 E 盘上 `runs.judge=["failed",1,"merge_judge judge: unknown judge bot bot-does-not-exist",null]` 和「config error 不重试」一致。C 的 `is disabled`（`:917-920`）同走 `NodeFail::config`，E 与 C 同形、仅文案不同成立。

6. **环境（PASS）** — 见上表：PID 37356 / CDP 63857 / mock 8765 / exe mtime 15:42:09 全部实测一致（PID 37356 存活，命令行即该 exe）。

7. **文档旧表述 / 计数 / 耗时（PASS，3 条发现）** — `VERIFICATION.md:1264` 已把 unknown judge bot 从「仍缺」改为第 5 跑已覆盖，README Next 段已删 `an unknown judgeBotId (unit-only)`；唯 README:599-600 第四轮段仍以现在时写 `Still unit-only … unknown judge bot` / `Not covered anywhere: a disabled judge bot, a single candidate, more than nine candidates`（发现 2）；两文档 `run16.out` 行数 25 实为 26（发现 1）；E 耗时 9.6s（run16.out 第 22 行 `9.6s`、第 23 行 `elapsedMs:9589`）与盘面/文档一致，且与 C（9589，pool 2 turn）、B2（9601，pool1+judge 1=2 turn）同模型（每 webview turn ≈4.7s），A（19223，4 turn）与 B1（14310，3 turn）同模型，无异常。

### 非阻断发现

1. **（低，文档计数）`run16.out` 实为 26 行，两处文档写 25** — `wc -l` = 26；构成 1 prep + 7×3（每场景 busy 首行 / 终态行 / `== final`）+ 1 `restored J` + 1 `SUMMARY` + 1 `ASSERTIONS all passed` + 1 `EXIT 0` = 26。`VERIFICATION.md:1250`「（`run16.out` 25 行）」与 `rust/README.md:686` "`run16.out` 25 lines" 均少 1（第 4 跑 6 场景的 23 行算法正确：1+18+1+1+1+1=23）。修：两处 25 → 26。

2. **（低，历史段旧表述）`rust/README.md:599-600` 仍以现在时说 unknown judge bot / disabled judge / 单候选 / >9 候选只单测** — 原文 `Still unit-only (p7_kinds …): reply "2" / "选 1" / unknown judge bot / unparseable reply (retryable). Not covered anywhere: a disabled judge bot, a single candidate, more than nine candidates.` 位于第四轮（P8.4）历史段，但用现在时且与第八轮（含场景 E）真壳已覆盖矛盾（Next 段已同步，此处漏改）。修：句首加 "As of P8.4" 或改成过去时并注明第八轮已跑。

3. **（极低，措辞）`VERIFICATION.md:1246`「ghost 不在成员里、也不在 `judge_bot_id` 之外」语义不通** — ghost 恰恰只出现在 `judgeBotId` 配置、不在 `memberBotIds` / `bots` 列表；建议改为「ghost 只出现在 `judgeBotId`，不在 `memberBotIds` / `bots` 列表」（与脚本 `memberBotIds=[botA,botB]`、`config.judgeBotId=ghostJudge` 一致）。

无阻断问题；本轮只改了 `REVIEW.md`（第一行 reviewed-by 注释 + 本节追加），未 commit、未重跑 `run16`、未改其他文件（未触碰任何源码 / 测试 / `VERIFICATION.md` / `rust/README.md` / 仓外脚本 / 盘面，未 checkout/stash）；改完后 `git status --short`：

```
 M REVIEW.md
 M VERIFICATION.md
 M rust/README.md
```

### 主线程处理（rev21 之后，commit 前）

- **nit 1（已修）** — `run16.out` 实为 **26 行**（1 prep + 7×3 场景日志 + restored J + SUMMARY + `ASSERTIONS all passed` + `EXIT 0`）；`VERIFICATION.md`（第 5 跑）与 `rust/README.md`（Eighth pass 尾）的「25 行 / 25 lines」→ 26。
- **nit 2（已修）** — `rust/README.md` 第四轮（P8.4）段 `Still unit-only … / Not covered anywhere: …` 改成过去时并加 "As of P8.4 (fourth pass)"，注明这些边界在第八轮（P8.8）真壳补跑。
- **nit 3（已修）** — `VERIFICATION.md` 第 5 跑「ghost 不在成员里、也不在 `judge_bot_id` 之外」→「ghost 只出现在 `judgeBotId`，不在 `memberBotIds`、也不在任何已建 bot 列表里」。
- 三处只改文档措辞/计数，未重跑 `run16`、未改源码与仓外脚本。

（此段由主线程在复审后追加；只改了 `REVIEW.md` 这一段 + 上文列出的 `VERIFICATION.md` / `rust/README.md`。）

## § rev22 — P8.8d subgraph Skipped-null 聚合 + 两层嵌套（run17）复审

**结论：PASS with non-blocking findings**（0 阻断；3 条低 + 3 条极低：`rust/README.md` 第九轮段 `subgraph{grad}` 笔误；S3 未断言 `events 9` 与 `node.skipped f` 且 `f.output == null` 用宽松 `==`；首跑无留档 stdout 而文档称首跑与复跑都 `ASSERTIONS all passed`；`verifyFinal` 的 `sg.out` 比对依赖键序；`VERIFICATION.md` 的 child1 `1622B` 是 S3 前快照、S3 后落盘还漏提 `cache.json`；脚本顶层 `connect()` 在 try/finally 之外）

### 范围

HEAD `eec3b9e`（P8.8c，2026-12-18 17:12:46 +0800；run17 在 17:16 跑，晚于该 commit）。`git status --short`：` M VERIFICATION.md`、` M rust/README.md`；`git diff --numstat`：`21/1 VERIFICATION.md`、`20/6 rust/README.md`；`git diff --check` 无输出（exit 0）。两文件纯 CRLF、无行尾漂移：`VERIFICATION.md` 155854 B、CRLF 1306 / LF 1306 / CR 1306；`rust/README.md` 62875 B、CRLF 751 / LF 751 / CR 751。产品源码 / 测试零 diff；`rust/target/debug/musedesk-desktop.exe` mtime `2026-12-18 15:42:09.245821700 +0800`、Length 15130624 → **未重编**属实。仓外 `verify-shell/`：`run17_subgraph_skipped.mjs` 17:16:20（14628 B，251 行）、`run17.out` 17:16:25（4153 B，13 行）；`cdp_client.mjs` 15:51:48、`mock_muse.py` 16:38:20、`events.jsonl` 17:07:29（仍是 run16 第 5 跑的 128 行：run17 图里没有 bot 节点，没碰 mock）。

**独立执行清单**（未重跑 run17、未改产品源码 / 测试 / 文档 / 盘面）：

- `git status --short` / `git diff --numstat` / `git diff --check` / 两文档 diff 全文；Python 统计字节与 CR/LF/CR 计数；`REVIEW.md` 首尾字节（首行注释 + 单 LF 结尾）。
- 通读 `run17_subgraph_skipped.mjs` 全文（251 行）与 `run17.out` 逐行（13 行；逐行字符数 186/60/993/64/1010/85/83/85/64/701/782/21/6）。
- 盘面 10 个目录（终跑 `-1e/-1f/-20/-21/-22` + 首跑 `-19/-1a/-1b/-1c/-1d`）：`project.json`（name / status / dispatches / 字节数）、`state.json` 的 `runs`、`events.jsonl` 逐行类型序列、`artifacts/` 名单与字节内容、目录与文件 mtime。
- 源码：`executor.rs:141-155`（`depth` / `MAX_SUBGRAPH_DEPTH=3`）、`:374-377` 与 `:487-528`（`chain` 队列 + 深度优先）、`:978-1094`（`run_subgraph` 全文）、`:700-740`（transform 的 `{{in_json}}`）、`graph.rs:402-413`（`extract_port`）、`:416-442`（`resolve_inputs`）、`:443-500`（`enqueue_ready` 的 Skipped 落定）、`:556-580`（`check_terminal` 的 `Done | Skipped`）、`:683-708`（`Fanout` / `NodeCompleted`）。
- `p7_kinds.rs` 的 `#[test]` 计数 = 13（与「13 passed」数一致；复审未重跑 `cargo test`，避免动 `target/`）。
- 环境：PID 37356 / StartTime 16:46:18 / 路径；TCP 63857 → PID 1240；`%LOCALAPPDATA%/com.musedesk.rust/EBWebView/DevToolsActivePort` = `63857\n/devtools/browser/3c38d437-…`；exe mtime。
- 两文档 `grep`（`Skipped sink` / `两层嵌套` / `没跑过` / `unit-only` / `Not covered` / `subgraph`）比对旧表述。
- 时间线：两次跑的 `now` —— 首跑 `1797585369206` = 17:16:09.206、终跑 `1797585384028` = 17:16:24.028；脚本 mtime 17:16:20 夹在中间 → 首跑先于「加 S3」的脚本改动，复跑 17:16:25 落 `run17.out`。

### 盘面 / 证据逐项核对（PASS）

| 项 | 盘上 / 日志事实 | 与文档 |
|---|---|---|
| S1 终跑 parent1 `proj-1a288703269-1f` | `completed`、dispatches 6、10 events（`project.started` / in 2 / sg 3 / out 3 / `project.completed`）、`runs` in+sg+out 全 `done`/attempt 1、`sg.output = {"dispatches":3,"out":{"f":null,"t":{"k":"t","v":"multi"}},"projectId":"proj-1a28870325d-1e"}`、`artifacts/` 仅 `out-1.md`（36 B = `{"f":null,"t":{"k":"t","v":"multi"}}`）、`node.subgraph` 文本 `project proj-1a28870325d-1e: 3 dispatch(es), completed=true failed=false cancelled=false` | 一致（0.3s / 261 ms 对 run17.out 第 2 行） |
| S1 child1 `-1e`（S1/S2 期间 → S3 之后） | S1/S2 期间目录只有 `artifacts/` + `project.json` 1622 B（run17.out 第 6 行 `e621a58069398f81:1622`，`unchanged=true`）；S3 后 `completed`/3 dispatches、`project.json` 1636 B、多出 `state.json` / `events.jsonl` / `cache.json` | 一致（尺寸措辞见发现 5） |
| S1 首跑 `-19` child1 / `-1a` parent1 | `-19`：`idle`、0 dispatches、1622 B、仅 `artifacts/` + `project.json`、无 `state.json`；`-1a`：`completed`、6、10 events、`sg.output` 指向 `-19`、`out-1.md` 36 B、`node.subgraph` 文本 `project proj-1a2886ff87a-19: 3 dispatch(es)…` | 一致（项目 id 对号） |
| S2 终跑 parent2 `-22` | `completed`、dispatches 8、10 events、`sg.output = {"dispatches":5,"out":{"kk":"c","v":{"k":"g","v":"gg-deep"}},"projectId":"proj-1a28870327e-21"}`、`out-1.md` 38 B = `{"kk":"c","v":{"k":"g","v":"gg-deep"}}`、`node.subgraph` 文本 `project proj-1a28870327e-21: 5 dispatch(es)…` | 一致（0.3s / 263 ms 对第 4 行） |
| S2 grand `-20` / child2 `-21` | 两者均 `idle`、0 dispatches、只有 `artifacts/` + `project.json`，928 B / 1271 B（run17.out 第 7/8 行 sha16 `13289f3122f609b9:928` / `6994efae5990ca1c:1271`、`unchanged=true`）；无 `state.json` / `events.jsonl` | 一致 |
| S2 首跑 `-1b`/`-1c`/`-1d` | `-1b` idle 928 B、`-1c` idle 1271 B、`-1d` `completed`/8/10 events/`sg.output` 指向 `-1c`/`out-1.md` 38 B | 一致 |
| S3 child1 `-1e`（重跑同目录） | `completed`、3 dispatches、9 events（`project.started` / in 2 / br 2 / t 2 / `project.completed` / `node.skipped:f`）；`runs`：`br` done `{"true":"multi"}`、`in` done `{"out":"multi"}`、`t` done `{"out":{"k":"t","v":"multi"}}`、`f` `skipped`/attempt **0**/output **null**；`artifacts/` 空 | 一致（`node.skipped f` 在 `project.completed` 之后，与文档「观察（未断言）」一致） |
| `run17.out` | 13 行；第 11 行 `SUMMARY`（S1/S2/S3 + ids）；第 12 行 `ASSERTIONS all passed`；第 13 行 `EXIT 0`；无 `FATAL` / `FAILURES` | 一致 |
| 对照：第八轮 C `proj-1a28867a9af-15` | 13 行，`… node.failed judge` → `node.skipped out` → `project.failed` | 与 VERIFICATION「第八轮 C 里 `node.skipped` 在 `project.failed` 之前」一致 |
| 环境 | PID **37356** `musedesk-desktop`（StartTime 2026-12-18 16:46:18，路径 `rust\target\debug\musedesk-desktop.exe`）；TCP 63857 → PID 1240；`DevToolsActivePort` 首行 **63857**；exe mtime 15:42:09 | 一致（壳是 rev21 那一个，未重启、未重编） |

### 逐项核对

1. **工作区与 diff 范围（PASS；笔误见发现 1）** — 只有 `VERIFICATION.md`（+21/-1）与 `rust/README.md`（+20/-6）有改动，产品源码 / 测试零 diff；`git diff --check` 干净；两文件纯 CRLF（CRLF==LF==CR），无整文件行尾重写。diff 内容与要求逐段一致：VERIFICATION 在「第八轮」段（第 1253 行止）之后、「未验证 / 已知缺口（真壳后）」（第 1275 行）之前新增「### 第九轮（P8.8d）…」标题 + 3 行说明 + S1/S2/S3 三行表 + 3 段说明（`null` ↔ S3 互证、目录快照与 `persist=false`、断言覆盖清单、事件序观察、transform sink 不落产物），并把缺口 bullet 的 `subgraph` 句改写成「已跑通单 sink / 多 sink / Skipped sink（第九轮 S1）/ 两层嵌套（第九轮 S2，2→5→8），深度上限拒绝分支仍只在单测」；README 在 Eighth pass 段后新增 "Ninth pass (P8.8d …)" 一段（6 行原文），Next 缺口段把「Still not run in a real shell window」收窄为「three accounts at once / focus switch / `MAX_SUBGRAPH_DEPTH` rejection branch」，并把 Skipped-null 与两层嵌套挂到第七轮 / 第九轮已跑面。

2. **脚本断言逻辑 / 退出码（PASS；见发现 2/4/6）** — `verifyFinal`（156-173 行）逐项对 `exp`：`errs` 空（`Array.isArray && length===0`）、`status`、`dispatches`、`events.length`、`exp.runs` 各节点 `state`、`runs.sg.output.out`（`JSON.stringify` 相等）、`.projectId`、`.dispatches`、`node.subgraph` 事件文本（`project <sgProjectId>: <sgDispatches> dispatch(es), completed=true failed=false cancelled=false`，`find` 取首条、`text` 被 `slice(0,160)` 截断但实文 ~90 字符，够）、`project.completed` + `node.completed` 存在、`artifacts` 仅 1 项且以 `out-1.md:` 开头、`texts["out-1.md"]` 精确等于期望串。实际 `sg.output.out` 的键序来自 `serde_json` 默认字典序（`f` < `t`），JS 字面量恰好同序，故相等成立（脆弱性见发现 4）。S1/S2 两个 `exp` 的 `sgOut` / `sgProjectId` / `sgDispatches` / `outText` 与盘面和 `run17.out` 完全对得上；S3（220-227 行）断言 `status=completed`、`dispatches=3`、`in/br/t` 均 `done`、`f.state="skipped"`、`f.attempt===0 && f.output==null`、无 `node.dispatched f`（未断言 `events.length===9` 与 `node.skipped f` 存在，见发现 2）。快照时机正确：`snapsBefore` 在 `createGraphs()` 之后、S1 之前（179-181 行），`snapsAfter` 在 S2 之后、S3 之前（206-208 行）——S3 会把 child1 写盘并改 `project.json`，放在 S3 前才能比出 `unchanged=true`；`snapDir` 递归按 `readdirSync().sort()`、文件算 `sha256[:16]:size`、目录记 `"dir"`，两侧序列化结果可比。`createGraphs()`（89-154 行）一次 `evaluate` 里建 5 个项目并返回 ids；graph 文本核对：child1 `br{field:"", equals:"multi"}`、t/f 模板 `{"k":"t","v":"{{in}}"}` / `{"k":"f","v":"{{in}}"}`（落盘 `project.json` 里 `\\"` 反转义正确，S3 `t.output.out = {"k":"t","v":"multi"}` 可证）、child2 `cy` 模板 `{"kk":"c","v": {{in_json}}}`、三处 `subgraph` 节点 `config.projectId` 指向正确 id（`sg.output.projectId` 与 `node.subgraph` 文本吻合）；`maxDispatches: 24`，父 8 < 24 不触预算。无 TDZ / 未初始化变量：`cdp`、`ev` 在 51-52 行、`failures`/`check`/`snapDir`/`runParent`/`createGraphs`/`verifyFinal`/`main` 均为顶层声明后再调用，`ids`/`f1`/`f2`/`f3`/`snaps*` 都是 `main()` 内 `const`，`exp` 为字面量对象；`runParent` 的 `final` 里用 `parentId` 参数注入 JSON，不依赖外层作用域。异常 / 退出码：顶层 `try { await main() } catch { log("FATAL", stack); failures.push("fatal: …") } finally { … }`；`finally` 有失败打 `FAILURES` 并 `process.exitCode = 1`，无失败打 `ASSERTIONS all passed`，随后总是打 `EXIT <0|1>` 并 `cdp.close()`；日志开头 `writeFileSync(outPath, "")` 清空、每行 `process.stdout.write` + `appendFileSync`。本次 `run17.out` 末两行 `ASSERTIONS all passed` / `EXIT 0` 与 `finally` 路径一致。`verifyFinal` 的失败只 `push` 不中断，S3 断言同理，因此三场景都跑完（盘上 5 个终跑项目可证）。

3. **盘面 10 目录（PASS）** — 见上表：终跑 5 个目录 `project.json.name` 为 `子项目-分支skipped-1797585384028` / `父项目-子图skipped-sink-…` / `孙项目-两层嵌套-…` / `子项目-两层嵌套-…` / `父项目-两层嵌套-…`，首跑 5 个为同一组名字加 `-1797585369206`；`status` / `dispatches` / `state.json.runs` / `events.jsonl` 行数与类型序列 / `artifacts` 名单与字节内容、`out-1.md` 36 B 与 38 B 全部与 `run17.out` 及两文档逐项相等。首跑与终跑结果同构（S1 6 dispatches / S2 8 dispatches / 子目录 `idle`），说明首跑 S1、S2 的结果与复跑一致；首跑 child1 `-19` 一直保持 `idle` + 1622 B + 无 `state.json`，反证首跑没跑过 S3；终跑 child1 `-1e` 在 S3 后才变 `completed` + 1636 B + 三个新文件。

4. **源码语义与计数（PASS）** — `run_subgraph`（`executor.rs:985-1093`）：自身 id 检查（`pid == self.project.id` → config 错）→ `depth` 检查（`self.depth >= MAX_SUBGRAPH_DEPTH` → config 错，`MAX_SUBGRAPH_DEPTH = 3` 在 `:155`，父 depth 0 / child2 depth 1 / grand depth 2，S2 未到边界，与文档「拒绝分支仍只在单测」一致）→ `Executor::nested(…, self.depth + 1)` + `child.start(self.now, runner)`（`persist=false`，所以 child1/grand/child2 目录不被写）→ 在**父**日志 `record_event("node.subgraph", …)`，文案逐字是 `project {pid}: {dispatches} dispatch(es), completed={completed} failed={failed} cancelled={cancelled}`，与盘上文本一致 → `child.state.dispatches > 0` 时 `GraphInput::Fanout { extra: child.state.dispatches }`，reducer `:683-688` 做 `st.dispatches = st.dispatches.saturating_add(*extra)`，所以父计数 = 自身 in 1 + sg 1（派发 sg 时已计）+ Fanout 3 + out 1 = 6，parent2 = 1+1+5+1 = 8，child2 = 1+1+2+1 = 5，grand = 1+1 = 2，与「层级 2→5→8」和 `sg.output.dispatches`（3 / 5）对得上。失败 / 取消 / 未完成三分支走 `NodeFail`（retryable / config），本次均未触发。`sinks` = 无出边节点（`!edges.any(e.from.node == n.id)`），child1 有 `t`、`f` 两个 sink → 走聚合分支 `{sinkId: sink_value(sinkId)}`；`sink_value` 取 `runs[id].output`（`None` → `Value::Null`），对象含 `out` 键时再取 `out`：`t` 的 `{"out":{"k":"t","v":"multi"}}` → `{"k":"t","v":"multi"}`，`f` 的 `output = None` → `null`，聚合结果 `{"f":null,"t":{"k":"t","v":"multi"}}`（`serde_json::Map` 字典序，故 `f` 在前）与盘上 `sg.output.out` 及 `out-1.md` 一致；child2 单 sink `cy` → `{"kk":"c","v":{"k":"g","v":"gg-deep"}}`，`{{in_json}}` 由 transform 求值器 `:718-730` 把孙图输出（已是 `{"k":"g","v":"gg-deep"}` 对象）当 JSON 值嵌入。`check_terminal`（`graph.rs:556-580`）对 sink 的落定条件是 `Done | Skipped`，所以 S3 里 `f` Skipped 也算落定、项目能 `project.completed`。`extract_port`（`graph.rs:402-413`）：对象取 `map.get(port)`，非对象且 `port == "out"` 时透传原值；`resolve_inputs`（`:416-442`）在上游 `Failed | Skipped | Cancelled` 或 `Done` 但端口取不到时返回 `Skipped`，`enqueue_ready`（`:461-469`）把该节点置 `Skipped`、`finished_at = now`（**不动 `attempt`**，故 `attempt` 保持 0）并发 `node.skipped`；`br` 输出只有 `{"true":"multi"}`，`f` 的入边源端口是 `false` → `extract_port` 返回 `None` → `f` 整支 Skipped。S3 事件序 `… node.completed t → project.completed → node.skipped f` 由 `chain`（`:488-528`）的 FIFO 队列 + `run_node` 内嵌套递归解释：`br` 完成那一轮 `cmds` 依次是 `node.completed br`、`node.dispatched t`、`RunNode t`、`node.skipped f`；`RunNode t` 出队时深度优先跑完 `t` 的 reduce，把 `node.completed t` 与 `project.completed` 先记掉（此时 `f` 已是 `Skipped`，`check_terminal` 不会早停），队列里剩下的 `node.skipped f` 最后才落盘。

5. **环境（PASS）** — 见上表：PID 37356 / StartTime 16:46:18 / 命令行即该 exe；CDP 63857（OwningProcess 1240）与 `DevToolsActivePort` 首行一致；exe `LastWriteTime` 15:42:09.2458217、Length 15130624，晚于 run17 的 17:16 仍是同一时刻 → 未重编。壳进程自 rev21（16:46:18 启动）以来未重启，与「未重编」互证。

6. **文档自洽 / 旧表述（PASS，2 条文档类发现）** — `VERIFICATION.md` 第九轮段与 `rust/README.md` Ninth pass 段的数字全部与盘面 / `run17.out` 对号：dispatches 6 / 8、层级 2→5→8、events 10（S1/S2）/ 9（S3）、`run17.out` 13 行、`out-1.md` 36 B / 38 B、`project.json` 1622 B / 928 B / 1271 B、0.3s、`node.subgraph` 文本、`sg.output` 三键。旧表述检索：`VERIFICATION.md` 里已无「仍缺：多 sink 里某个 sink 是 `Skipped`」「嵌套两层真壳没跑过」，缺口 bullet 第 1293 行改成了已跑面 + 深度上限单测；`rust/README.md` 的 `Still not run in a real shell window` 已不再包含 nested / Skipped-null，只留三账号并发、真站焦点切换、`MAX_SUBGRAPH_DEPTH` 拒绝分支；`unit-only` 仅剩 README:599 的 P8.4 历史段，且已改成过去时并注明第八轮真壳补跑（rev21 nit 2 的修法仍在）；`Skipped sink` 仅出现在 README:349（描述 `check_terminal` 的旧语义，非缺口）与 689（本轮新增描述）。行尾 / 字节数无异常。唯一笔误在 README:696（见发现 1）。

### 非阻断发现

1. **（低，文档笔误）`rust/README.md:696` 写成 `csg(subgraph{grad})`** — 应为 `grand`（同段上一行 `grandchild`、`VERIFICATION.md:1265` 写的是 `csg(subgraph{grand})`，脚本 `createGraphs` 也是 `grand`）。修：`grad` → `grand`。

2. **（低，断言覆盖）S3 缺两条文档/交办里已写明的断言** — 脚本 220-227 行没有 `check(f3.events.length === 9, …)`，也没有 `some(e => e[0] === "node.skipped" && e[1] === "f")`；`f.output == null` 用宽松 `==`（`undefined` 也会通过，弱于「output 为 null」）。盘上 `-1e` 实为 9 行且 `node.skipped:f` 在第 9 行、`f.output = null`，`VERIFICATION.md:1266` 的「9 events / 有 `node.skipped f`」是盘面事实而非脚本断言（第 1271 行的断言覆盖清单没把这两条算进去，措辞准确）。修：S3 加 `check(f3.events.length === 9, …)` 与 `check(f3.events.some(e => e[0] === "node.skipped" && e[1] === "f"), …)`，并把 `== null` 换成 `=== null`。

3. **（低，证据留档）首跑没有留档日志，文档却称首跑与复跑都 `ASSERTIONS all passed` / `EXIT 0`** — 脚本第 23 行开跑即 `fs.writeFileSync(outPath, "")` 截断，所以现在只剩复跑的 13 行 `run17.out`；首跑（17:16:09.206 创建 `-19..-1d`）的 stdout / 退出码未落盘，`VERIFICATION.md:1259-1260` 的「首跑 … 与 … 复跑（下表 id）都 `ASSERTIONS all passed` / `EXIT 0`」中首跑那一半只能由盘上 `-19..-1d` 的结果（S1 6 dispatches、S2 8 dispatches、子目录 `idle`）间接印证，不能直接证实。修：脚本支持 `RUN17_OUT` 环境变量（或复跑前把 `run17.out` 改名 `run17.first.out`）保留首跑日志；文档退回为「首跑只留盘面项目 `-19..-1d`，其 `run17.out` 被复跑覆盖」。

4. **（极低，断言脆弱）`verifyFinal` 用 `JSON.stringify(sg.out) === JSON.stringify(exp.sgOut)` 比对，依赖键序** — 实际值来自 `serde_json::Map`（默认 BTreeMap，键按字典序：`f`/`t`、`kk`/`v`、`k`/`v`），正好与脚本里的字面量顺序一致才通过；若 sink id 的字典序与字面量顺序不同（如 sink `a`、`m` 写成 `{m:…, a:…}`）就会误报失败。修：比较前按键递归排序，或改用 `node:assert` 的 `deepStrictEqual`。

5. **（极低，文档措辞）`VERIFICATION.md:1269-1270` 的「child1 只有 `artifacts/` 与 `project.json` 1622B … S3 之后 child1 目录才落 `state.json` / `events.jsonl`」是 S3 前快照口径** — S3 之后盘上 child1（`-1e`）的 `project.json` 已是 1636 B（`status` `idle`→`completed`、`dispatches` 0→3、`completedAt` 1797585384916），且新落盘的是三个文件（`state.json` / `events.jsonl` / **`cache.json`**），原文漏了 `cache.json`。盘上首跑 child1 `-19` 仍是 1622 B / `idle`，可作 1622 的对照。修：补一句「1622B 为 S3 前尺寸，S3 后 1636B；S3 后新增 `state.json` / `events.jsonl` / `cache.json`」。

6. **（极低，脚本健壮性）`const cdp = await connect(port)` 在第 51 行顶层，不在 `try/finally` 内** — 若 CDP 端口连不上，脚本以未捕获的 top-level rejection 退出（进程 exit 1，stderr 有堆栈），但 `run17.out` 已被第 23 行截断为空、既无 `FATAL` 也无 `EXIT 1` 行。修：把 `connect` 挪进 `try`（`let cdp = null;` 提到外层，`finally` 里 `cdp?.close()`），或先写一行 `FATAL connect failed` 再退出。

无阻断问题；本轮只改了 `REVIEW.md`（第一行 reviewed-by 注释 + 本节追加），未 commit、未重跑 `run17`、未改其他文件（未触碰任何源码 / 测试 / `VERIFICATION.md` / `rust/README.md` / 仓外脚本 / 盘面，未 checkout/stash、未重启进程）；改完后 `git status --short`：

```
 M REVIEW.md
 M VERIFICATION.md
 M rust/README.md
```

### 主线程处理（rev22 之后，commit 前）

- **nit 1（已修）** — `rust/README.md` 的 `csg(subgraph{grad})` → `csg(subgraph{grand})`。
- **nit 2（已修 + 复跑）** — `run17_subgraph_skipped.mjs` 的 S3 补 `events.length === 9`、`node.skipped f` 存在、`f.output === null` 严格比较（原宽松 `==`）；然后**第 3 跑**复测：`proj-1a28874ccc0-23`(child1) / `…4cccc-24`(parent1) / `…4ccd9-25`(grand) / `…4cce5-26`(child2) / `…4ccf3-27`(parent2) → `ASSERTIONS all passed` / `EXIT 0`（`run17.out` 13 行）。VERIFICATION 第九轮改为三跑记录、表内 id 换成第 3 跑。
- **nit 3（已修）** — VERIFICATION 写明第 1 跑 stdout 未单独留档（`run17.out` 开跑即清空），首跑绿由当时 `RC=0` 与盘面 `-19..-1d` 印证；第 2 跑（`-1e..-22`）为 S3 首跑、`run17.out` 13 行；第 3 跑（`-23..-27`）为 S3 断言加严后的最终跑。
- **nit 4（保留）** — `verifyFinal` 用 `JSON.stringify(sg.out)` 比对依赖键序；`serde_json` 默认 `Map` 为 `BTreeMap`，键序按字典序确定（本轮 `f` 在 `t` 前、`kk` 在 `v` 前），不改。
- **nit 5（已修）** — VERIFICATION 注明 child1 `project.json` 1622→1636B（S3 后），新落盘 `state.json` / `events.jsonl` / `cache.json` 三个文件。
- **nit 6（保留）** — 顶层 `await connect(port)` 仍在 try/finally 之外；连不上时 Node 以未捕获 rejection 退出（非 0），只是 `run17.out` 为空、无 `EXIT` 行；脚本是仓外一次性验证件，不改。

（此段由主线程在复审后追加；只改了 `REVIEW.md` 这一段 + 上文列出的 `VERIFICATION.md` / `rust/README.md` / 仓外 `verify-shell/run17_subgraph_skipped.mjs`。）

## § rev23 — P8.8e 三账号并发（run18）复审

**结论：PASS with non-blocking findings**（0 阻断；3 条低 + 2 条极低：`VERIFICATION.md` 第十轮表复跑 id 配了首跑 `#` 序号——`#35/#19/#3/#37` 实为 `-29/-2a/-2b/-2c`，复跑 `-2e/-2f/-30/-31` 应为 `#39/#21/#7/#41`；两文档「串行 ≥3×(3.0+4.6)≈23s」把 3s delay 与 4.5s 轮询量化开销相加，实际串行约 18–19.5s；首跑 stdout 被复跑覆盖，「首跑同样 EXIT 0 / 7.375s / 6449ms / 4.851s」无原始日志；`connect()` 在顶层 `try/finally` 之外；`ts` 是 mock 页面 `Date.now()`（发送前 renderer 时钟）而非服务端接收时间，文档未注明口径）

### 范围

HEAD `45f0f56`（P8.8d，2026-12-18 17:22:00 +0800）。`git status --short`：` M VERIFICATION.md`、` M rust/README.md`；`git diff --numstat`：`23/2 VERIFICATION.md`、`18/3 rust/README.md`；`git diff --check` 无输出（exit 0）。两文件纯 CRLF、无行尾漂移：`VERIFICATION.md` 159625 B、CRLF 1330 / LF 1330 / CR 1330；`rust/README.md` 64122 B、CRLF 766 / LF 766 / CR 766。diff 仅：VERIFICATION 在「第九轮」段后、「未验证 / 已知缺口（真壳后）」前新增「### 第十轮（P8.8e）：三账号并发…」标题 + 说明 + P0/Phase1/P4 三行表 + 5 段（首跑、4.6s 开销推算、断言覆盖、project_start/切片说明），并把并发缺口 bullet 改为三账号已跑面；README 在第九轮段后新增 "Tenth pass (P8.8e — three accounts at once…)" 段，Next 缺口段把 `three accounts at once` 从未跑移到第十轮已跑面、把 `Two-account concurrency…` 句补上三账号。产品源码 / 测试零 diff；`rust/target/debug/musedesk-desktop.exe` mtime `2026-12-18 15:42:09.245821700 +0800` → **未重编**属实。仓外 `verify-shell/`：`run18_three_accounts.mjs` 17:27:51（11308 B，234 行）、`run18.out` 17:28:39（5601 B，14 行）、`events.jsonl` 17:28:35（111392 B，138 行）、`mock_muse.py` 16:38:20（5949 B，未改）。

**独立执行清单**（未重跑 `run18`、除 `REVIEW.md` 外未改任何文件、未改产品源码 / 测试 / 文档 / 盘面）：

- `git status --short` / `git diff --numstat` / `git diff --check` / 两文档 diff 全文；Python 统计两文件字节与 CRLF/LF/CR 计数；`head -1 REVIEW.md`。
- 通读 `verify-shell/run18_three_accounts.mjs` 全文（234 行）与 `run18.out` 逐行编号（14 行），对照 `cdp_client.mjs` 的 `connect/evaluate/sleep`。
- 盘面 10 个目录（首跑 `-28/-29/-2a/-2b/-2c`，复跑 `-2d/-2e/-2f/-30/-31`）：逐个读 `project.json`（name / status / dispatches / createdAt / completedAt）、`state.json` 的 `runs`（state / attempt）、`events.jsonl` 类型序列（10 行）、`artifacts/out-1.md` 全文与 `[tag] echo:` / `#seq`。
- `verify-shell/events.jsonl`：`wc -l` = 138；最后 12 行逐行解析（129–138 为 run18 两跑增量：每跑 P0 1 + Phase1 3 + P4 1），按 prompt 内 `说明：…` 核对 tag 与标记。
- 真壳只读 CDP（63857）：`list_bots` 与 `get_state` 中 `mock-bot-C` / `mock-C` 的 id、role、enabled、accountId、url。
- 源码：`rust/apps/desktop/src/bot_cmds.rs:266-406`（`REPLY_POLL_MS=1500`、`REPLY_STABLE_POLLS=2`、`run_prompt_in_webview` 轮询循环、`account_turn_lock`、`WebviewRunner::run`）与 `rust/crates/musedesk-runtime/src/executor.rs:1290-1460`（`build_request` 的 BotChat 分支、`chat_request_for`、`finalize_reply`）；`p7_kinds.rs` 的 `#[test]` 计数 = 13（复审未重跑 `cargo test`，避免动 `target/`）。
- 环境：PID 37356 存活与命令行、TCP 63857 / 8765 属主、`%LOCALAPPDATA%/com.musedesk.rust/EBWebView/DevToolsActivePort` 首行、exe mtime。
- 两文档 `grep`（`三账号` / `three accounts` / `仍缺` / `Still not run` / `#35` / `#37` / `23s`）比对旧表述与数值。

### 盘面 / 证据逐项核对（PASS）

| 项 | 盘上 / 日志事实 | 与文档 |
|---|---|---|
| 复跑 P0 `proj-1a2887b2d25-2d` | `completed`、dispatches 3、10 events（`project.started` / in 2 / bot 3（dispatched、artifact、completed）/ out 3 / `project.completed`）、`runs` 三节点 `done`/attempt 1、`artifacts` `out-1.md`+`bot-1.md`、`out-1.md` = `[C] echo:… #5`；`run18.out` 第 2 行 `elapsed=4780ms mock+1`；mock 第 134 行 C `ts=1797586103635`、说明 `预热P0 柠檬派 delay=200` | 一致（4.78s / mock +1 / `[C] echo:`） |
| 复跑 Phase1 `-2e`(A) / `-2f`(B) / `-30`(C) | 三项目全 `completed`、dispatches 3、10 events、runs in/bot/out `done`/attempt 1；`out-1.md` 分别 `#39` / `#21` / `#7`，各自只含自己的 `[A]/[B]/[C] echo:`；`run18.out` 第 4 行 `elapsed=6438ms`，settle `at` = 1797586114794(A) / …4783(B) / …4779(C)（极差 15ms）；mock 第 135–137 行 tag C/B/A、`ts` `1797586108539`/`…539`/`…540`（极差 1ms），prompt 分别含 `P3 樱桃派` / `P2 香蕉派` / `P1 苹果派` 且不含别的标记 | 盘面/日志一致；表内 `#35/#19/#3` 是首跑值（发现 1） |
| 复跑 P4 `proj-1a2887b5989-31` | `completed`、dispatches 3、10 events、runs `done`/attempt 1、`out-1.md` = `[A] echo:… #41`；`run18.out` 第 10 行 `elapsed=4845ms mock+1`；mock 第 138 行 A `ts=1797586115005`、说明 `回归P4 葡萄派 delay=200` | pid / 4.845s / mock +1 一致；`#37` 是首跑值（发现 1） |
| 首跑 `-28`(P0) / `-29`(A) / `-2a`(B) / `-2b`(C) / `-2c`(P4) | 五项目全 `completed`、dispatches 3、10 events、runs `done`/attempt 1；`out-1.md` = `#1` / `#35` / `#19` / `#3` / `#37` 且各自单 tag；mock 第 129–133 行：P0 C `1797586081128`、Phase1 C/A/B `1797586086282`/`…282`/`…287`（极差 5ms）、P4 A `1797586092705`，标记 `柠檬派` / `樱桃派` / `苹果派` / `香蕉派` / `葡萄派` | 项目 id、结果、`ts` 极差 5ms 一致；7.375s / 6449ms / 4.851s / `EXIT 0` 无留档日志（发现 3） |
| `verify-shell/events.jsonl` | 共 **138** 行 = rev22 后的 128 行（run17 未碰 mock）+ 10 行（两跑各 P0 1 + Phase1 3 + P4 1）；第 129–138 行 tag 序列 `C/C/A/B/A` ×2，`ts` 与 `说明：…` 标记逐行吻合（见上两行） | 一致 |
| 壳内状态（CDP 只读） | `list_bots` 新增 `mock-bot-C`：id `bot-1a2887ac89b-0`、accountId `acct-1a2887ac4c8-0`、role `worker`、enabled `true`；`get_state` 新增账号 `mock-C`：id `acct-1a2887ac4c8-0`、url `http://127.0.0.1:8765/chat?tag=C`；账号 / bot 各 8 个 | 一致 |
| `run18.out` | 14 行；第 1 行 `prep C: {"accC":"acct-1a2887ac4c8-0",...}`；第 12 行 `SUMMARY`（Phase1 pids、elapsedMs 6438、sends C/B/A、spread 1）；第 13 行 `ASSERTIONS all passed`；第 14 行 `EXIT 0`；无 `FATAL` / `FAILURES` | 一致 |
| 源码语义 | `account_turn_lock` 是 `HashMap<account_id, Arc<Mutex<()>>>`，`WebviewRunner::run` 按 account 取锁后 `block_on(run_prompt_in_webview)` → 异号不共享锁、同号串行；`run_prompt_in_webview` 每 1.5s 轮询、连续 2 次相同才返回（≥3 次轮询 ≈4.5s，delay=200 实测 4.78/4.85s 对得上）；`build_request` BotChat 取 bot/account，`chat_request_for` 组 prompt，`finalize_reply` 写 `bot-1.md` 并记 `node.artifact` → 每项目 dispatch in+bot+out=3、events 10（含 bot 的 dispatched/artifact/completed 与 out 的 artifact） | 一致（推算措辞见发现 2） |
| 环境 | PID **37356** 存活，命令行 `/e/第二电脑/Muse desk/muse-desk/rust/target/debug/musedesk-desktop`；TCP 63857 → PID 1240、8765 → PID 6912；`DevToolsActivePort` = `63857\n/devtools/browser/3c38d437-8325-42b9-bf71-e148717a9d09`；exe mtime 15:42:09.2458217 | 一致（同一壳、未重编、未重启） |

### 逐项核对

1. **工作区与 diff 范围（PASS；数值见发现 1/2/3）** — 只有 `VERIFICATION.md`（+23/-2）与 `rust/README.md`（+18/-3）有改动，产品源码 / 测试零 diff；`git diff --check` 干净；两文件纯 CRLF（CRLF==LF==CR）、字节数与行数一致，无整文件行尾重写。diff 内容与交办一致：VERIFICATION 加第十轮标题/说明/三行表/推断段并把并发缺口 bullet 里「仍缺：三账号同时跑」改成三账号已跑（保留 `broadcast_prompt` / `handoff_conversation` 与焦点切换缺口）；README 加 Tenth pass 段、Next 段从 `Still not run` 删去三账号并把它挂到第十轮已跑面、`Two-account concurrency…` 句补上 `three accounts at once in the tenth (run18)`；`git grep` 无「仍缺：三账号 / three accounts at once」残留（只剩已跑叙述）。

2. **脚本断言逻辑 / 退出口径（PASS；发现 4/5）** — `run18_three_accounts.mjs` 无 TDZ / 未初始化：`port/outPath/mockLog/log/failures/check/mockLines/mockCount/cdp/ev/prepC/makeProject/startAll/finalOf/verifySolo/main` 均先声明后调用，`marker` 在 Phase1 前定义；`prepC` 用 `get_state` / `create_account` / `list_bots` / `create_bot` 幂等查找并断言 `acc.url` 与 `bot.enabled===true`；`makeProject` 在 bot 缺失 / disabled 时返回 `err` 并 throw，graph 为 `in→bot_chat{botId}→out`、`maxDispatches:12`，`create_project` 名称带 `Date.now()`；`startAll` 在同一次 `evaluate` 的循环里同时 `invoke("project_start")`，回调存 `window.__conc18[pid]`（`ok/status/at`），轮询 `sleep(150)` 直到三个都非空，60s 超时 `throw` 不静默返回；`finalOf` 对每个 `invoke` 都 `try/catch` 记入 `errs`（无吞错）；`verifySolo` 断言 `errs` 空、`status==="completed"`、`dispatches===3`、`events.length===10`、runs `in/bot/out` 的 state 均 `"done"`、`out` 含 `[tag] echo:`；Phase1 额外断言每个 `t.done[p.id]` 的 `ok===true && status==="completed"`、out 不含另外两个 tag；mock 用 `before = mockLines()` 行数切片 `slice(before.length)`（不依赖旧行内容）、恰好 3 行、`byTag` 覆盖 `{A,B,C}`、每行 prompt 含自己标记且不含别人标记、`ts` 极差 ≤1500ms；`P0/P4` 各断言 mock 行 +1；`elapsed` 断言 `>=2500 && <7500`；`try/catch/finally` 打 `FATAL` / `FAILURES` / `ASSERTIONS all passed` / `EXIT`，失败 `process.exitCode=1` 与 `EXIT 1` 一致，最后 `cdp.close()`。边界观察：`verifySolo` 未断言 `attempt===1` 与 `#seq`（文档表写 attempt 1 为盘面事实，断言清单只承诺 done；`#` 未承诺）；跨 tag 排除只在 Phase1 断言；`const cdp = await connect(port)` 在顶层 `try/finally` 之外（发现 4）；`ts` / settle `at` 为页面时钟、`elapsed` 为 Node 侧时钟（发现 5）。

3. **盘面 10 项目（PASS；序号见发现 1）** — 10 个目录全在且 `project.json.name` 为 `三号并发-预热-P0/并行-P1..P3/回归-P4-<ts>`；全部 `completed`、dispatches 3、`events.jsonl` 10 行、`state.json` 三节点 `done`/attempt 1、`artifacts` 含 `out-1.md` 与 `bot-1.md`、`out-1.md` 只含自己的 `[tag] echo:`（A/B/C 对应 `-29/-2e`、`-2a/-2f`、`-2b/-30`，P0 `-28/-2d` 为 C，P4 `-2c/-31` 为 A）。复跑三组 `#seq` 分别为 `-2d #5`、`-2e/-2f/-30 #39/#21/#7`、`-31 #41`；首跑为 `-28 #1`、`-29/-2a/-2b #35/#19/#3`、`-2c #37`。盘面 `project.json.completedAt` 仍是步开始时的冻结时间（如 `-2e` 1797586108450 与 mock 发送 `…108539` 相差 89ms），与文档「事件日志不能算耗时」一致。

4. **mock `events.jsonl` 与时钟口径（PASS；发现 5）** — 138 行；增量 10 行按两跑分组，tag 集合 `{A,B,C}` 齐、每行 prompt 含对应 `说明：…` 标记（P0 柠檬派 / P1 苹果派 / P2 香蕉派 / P3 樱桃派 / P4 葡萄派）且不含别的标记；复跑 Phase1 `ts` 极差 1ms（`…08539/…08539/…08540`）、首跑 5ms（`…86282/…86282/…86287`）；`ts` 来自 `mock_muse.py` 页面脚本 `fetch('/_event', { body: JSON.stringify({tag, prompt, href, ts: Date.now()}) })`，是 **renderer 页面时钟**在发送前的时刻，由 Python 服务端原样追加进文件，不是服务端收到请求的时钟；`send ts spread` 只能证明三次发送动作在页面时钟上同时，不测服务端到达/处理时间。

5. **壳内状态（PASS）** — 见上表：`mock-C` 与 `mock-bot-C` 的 id / url / role / enabled / accountId 与脚本 `prepC` 输出、`run18.out` 第 1 行及文档逐字一致；本轮只读查询，未创建 / 修改任何壳体数据。

6. **源码语义（PASS；推算见发现 2）** — `account_turn_lock(account_id)` 按账号 id 返回独立 `Arc<Mutex<()>>`，`WebviewRunner::run` 在 blocking 线程上持该锁调用 `run_prompt_in_webview`：三个不同账号（botA/B/C 各绑 acct-A/B/C）互不共享锁，可并行；同账号才排队。`run_prompt_in_webview` 的固定开销来自轮询：发送后每 `REPLY_POLL_MS=1500` 读一次最后气泡，`REPLY_STABLE_POLLS=2` 需连续两次相同，即使回复即刻出现也需 3 次读取（≈4.5s），与 delay=200 的 P0/P4 4.78/4.85s 吻合；`REPLY_TIMEOUT_MS=240_000` 未触及。每项目 3 dispatches = in 1 + bot 1 + out 1；10 events = `project.started` + in(dispatched/completed) + bot(dispatched/artifact/completed) + out(dispatched/artifact/completed) + `project.completed`，与 10 个目录逐一吻合。

7. **环境（PASS）** — 见上表：PID 37356 存活且就是该 exe；`DevToolsActivePort` 63857 与端口监听一致；8765 由 PID 6912（mock python）监听；exe mtime `15:42:09.245821700` 未变，源码零 diff → 未重编；`p7_kinds.rs` 13 个 `#[test]` 与「13 passed」计数一致（未重跑）。

8. **文档自洽 / 旧表述（PASS；发现 1/2/3/5）** — 第十轮段与 README Tenth pass 段的 elapsed 6438ms、mock 极差 1ms/5ms、P0 4.78s、P4 4.845s、10 events / 3 dispatches、20 个新项目 id、mock 138 行、assertions 覆盖清单均可与盘面 / `run18.out` 对号，唯 `#35/#19/#3/#37` 与复跑 id 不对应（发现 1），串行 23s 推算偏高（发现 2），首跑数值无留档（发现 3），时钟口径未注明（发现 5）；`VERIFICATION.md` 缺口 bullet 已无「仍缺：三账号同时跑」，README `Still not run in a real shell window` 已只剩焦点切换与 `MAX_SUBGRAPH_DEPTH` 拒绝分支，`Two-account concurrency…` 已补三账号。

### 非阻断发现

1. **（低，文档数值串用）`VERIFICATION.md:1287-1288` 复跑项目 id 配了首跑 `#` 序号** — 表中 Phase1 项目是复跑 `-2e/-2f/-30`，但 `out-1.md` 写 `#35/#19/#3`；P4 项目是复跑 `-31`，却写 `#37`。盘上这些序号属于首跑 `-29/-2a/-2b/-2c`；复跑实际为 `-2e #39`、`-2f #21`、`-30 #7`、`-31 #41`（mock 第 135–138 行与 `run18.out` 第 5/6/7/11 行均可证）。`rust/README.md` 第十轮段未写具体 `#`，无此错。修：VERIFICATION 表里 4 处改成 `#39 / #21 / #7` 与 `#41`（或明确标为首跑数值并换回首跑 id）。

2. **（低，文档推算）两文档「串行 ≥ 3×(3.0s+4.6s)≈23s」把 3s delay 与轮询量化开销重复相加** — `run_prompt_in_webview` 的 `4.6s` 固定开销本身已经是 `REPLY_POLL_MS=1500 × 3 次轮询 ≈4.5s`（`REPLY_STABLE_POLLS=2` 再加首次读取）；delay=3000 的回复落在第 3 秒，只会多约 1 次轮询，单 turn ≈6.0–6.5s（两跑并行实测 6438 / 6449ms 正好是该量级），串行 3 个应约 `3×6.0–6.5 ≈ 18–19.5s`，而非 23s。并行结论（6.44s 远小于串行 ~18s，且 `ts` 极差 1–5ms）不受影响。修：`VERIFICATION.md:1292-1293` 与 `rust/README.md:714-715` 把 `23s` 改为约 `18–19s`，并把 4.6s 注成「轮询量化固定开销，随 delay 只按 1.5s 步进增加」。

3. **（低，证据留档）首跑 stdout / 退出码被复跑覆盖** — 脚本第 16 行 `fs.writeFileSync(outPath, "")` 开跑即截断 `run18.out`，所以现存 14 行只是复跑；文档 `VERIFICATION.md:1290-1291`「首跑（`-28/-29/-2a/-2b/-2c`）同样 `EXIT 0`：P0 7.375s、Phase1 6449ms、P4 4.851s」中的耗时与退出码无原始日志可核（盘上 5 个首跑目录、mock 5 行、`ts` 极差 5ms 与 ~6s 量级时间线可间接印证首跑确实发生；复跑 7.375/6449 不能反推首跑精确值）。与 rev22 发现 3 同类。修：保留首跑输出（`RUN18_OUT` 环境变量或复跑前改名 `run18.first.out`），或文档把首跑耗时标为「现场读数、无留档 stdout」。

4. **（极低，脚本健壮性）`const cdp = await connect(port)`（第 31 行）在顶层 `try/finally` 之外** — 连不上 CDP 时 `run18.out` 已被第 16 行清空，进程以未捕获 top-level rejection 退出，既无 `FATAL` 也无 `EXIT 1` 行（与 rev22 发现 6 同型）。修：`let cdp = null;` 提前，`connect` 移入 `try`，`finally` 里 `cdp?.close()`；或 connect 失败先 `log("FATAL", …)` 再退出。

5. **（极低，文档口径）`ts` / settle `at` 为页面时钟、`elapsed` 为 Node 侧时钟，文档未注明** — mock 的 `ts` 是页面 JS `Date.now()`（`fetch` 发出前，renderer 时钟，服务端仅原样追加）；`window.__conc18[pid].at` 也是页面 `Date.now()`；`elapsed` 是 Node 驱动 `Date.now()` 从 `evaluate` 前到三个 `project_start` promise 全部 settle 的墙钟，包含 invoke 往返与 ≤150ms 轮询粒度，不含建项目与 P0 预热。文档说「发送 `ts` 极差」「elapsed」本身准确，但建议在 `VERIFICATION.md:1292-1296` 或 README 括号注一句「`ts` = mock 页面发送前 `Date.now()`（非服务端到达时刻）；`elapsed` 含驱动轮询粒度」，避免读者误当成服务端收包时间 / 精确执行时长。另 `verifySolo` 只断言 runs 三个 state=`done`（未断言 attempt=1），表内 attempt 1 为盘面事实、断言清单措辞一致，无需改代码。

无阻断问题；本轮只改了 `REVIEW.md`（第一行 reviewed-by 注释 + 本节追加），未 commit、未重跑 `run18`、未改其他文件（未触碰任何源码 / 测试 / `VERIFICATION.md` / `rust/README.md` / 仓外脚本 / 盘面，未 checkout/stash）；改完后 `git status --short`：

```
 M REVIEW.md
 M VERIFICATION.md
 M rust/README.md
```

### 主线程处理（rev23 之后，commit 前）

- **nit 1（已修）** — `VERIFICATION.md` 第十轮表 Phase1 三处 `#` 改回复跑实际值 `[A] #39` / `[B] #21` / `[C] #7`，P4 改 `#41`；首跑序号 `#1` / `#35` / `#19` / `#3` / `#37`（首跑 P4 `-2c` 为 `#37`）另在首跑说明句里列出，不再与复跑 id 混用。
- **nit 2（已修）** — 两文档把 23s 推算改为：`4.6s` 是轮询量化开销（`REPLY_POLL_MS=1500` × 3 次轮询，`REPLY_STABLE_POLLS=2` 再加首次读取），`delay=3000` 只多约 1 次 1.5s 轮询 → 单 turn ≈6.0–6.5s，三个 turn 串行应 ≥ ~18–19.5s（`VERIFICATION.md` 第十轮段与缺口 bullet、`rust/README.md` Tenth pass 段同步）；并行结论不变。
- **nit 3（已修：标注，未重跑）** — 首跑 stdout 被复跑覆盖是既成事实，不重跑（重跑也不是首跑）；`VERIFICATION.md` 把首跑耗时明确标为「现场读数、无留档 stdout」，由盘上 5 个首跑目录、mock 对应 5 行与 ~6s 量级时间线间接印证。
- **nit 4（保留）** — `const cdp = await connect(port)` 仍在顶层 `try/finally` 之外；仓外一次性验证脚本，不改。
- **nit 5（已修 + 保留）** — `VERIFICATION.md` 第十轮段末加「时钟口径」句、`rust/README.md` Tenth pass 末加 `Clocks:` 句（`ts` = mock 页面 `fetch` 前 `Date.now()`，非服务端到达；`elapsed` = Node 墙钟含 invoke 往返与 ≤150ms 轮询粒度）；`verifySolo` 不断言 `attempt===1`、表内 attempt 1 为盘面事实，断言清单措辞一致，不改脚本。

（此段由主线程在复审后追加；只改了 `REVIEW.md` 这一段 + 上文列出的 `VERIFICATION.md` / `rust/README.md`，未改仓外脚本、未改源码、未重跑 `run18`。）


## § rev24 — P8.9 账号窗口嵌入修复（run19）复审

**结论：PASS with non-blocking findings**（0 阻断；主修复成立：`screen_rect` 改用主窗 client 原点（`inner_position`）+ `apply_rect` 按窗自身 `inner_position - outer_position` 补偿后 `set_position(PhysicalPosition)` / `set_size(PhysicalSize)`，普通与最大化两态账号窗口都精确贴上 stage（S1–S7，含隐藏窗），`hide_other_account_windows` / `accounts_set_visible` / `apply_stage_to_windows` / `settle_stage` 编译与锁/竞态自洽；非阻断：遗漏 `theater_cmds::activate_window`（`bot_chat`/广播/接力仍多窗同显且跑完不隐藏）；`settle_stage` 实为**间隔** 120/360/720ms（累计 120/480/1200）；VERIFICATION 的 97/16 几何归属错位；三次构建失败叙述无留档且「4 条失败 / 实际 outer +84/+51 / 隐藏页标题」与现存断言/首绿输出不符；表「终跑（第 3 次构建）」S8 取复跑值未标首绿差异；`accounts_set_visible(true)` 新增 `set_focus()` 未入文档；`Moved`/每次 `stage_set_bounds` 都 spawn settle 无去抖；`apply_stage_to_windows` 吞每窗错误 + 旧 settle 读-贴窄竞态；`view_spec.rs` 仍写 outer=client 的旧注释）

### 范围

HEAD `b827499`（P8.8e）。`git status --short`：` M VERIFICATION.md`、` M rust/README.md`、` M rust/apps/desktop/src/main.rs`；`git diff --numstat`：`34/1 VERIFICATION.md`、`33/4 rust/README.md`、`74/19 rust/apps/desktop/src/main.rs`；`git diff --check` 无输出（exit 0）。`VERIFICATION.md` 165180 B、CRLF 1365 / LF 1365 / CR 1365；`rust/README.md` 67236 B、CRLF 798 / LF 798 / CR 798（两文档纯 CRLF 保持）；`REVIEW.md` 改前 290824 B、LF 1476、CR 0。产品源码仅 `rust/apps/desktop/src/main.rs`：`use std::time::{Duration, SystemTime, UNIX_EPOCH}`、tauri import 换 `PhysicalPosition`/`PhysicalSize` 去掉 `LogicalPosition`/`LogicalSize`（全 `rust/apps/desktop/src` 无残留引用）；`theater_cmds.rs` / `bot_cmds.rs` / `rust/crates` 零 diff。`rust/target/debug/musedesk-desktop.exe` mtime `2026-12-18 18:17:22` 晚于 `main.rs` `18:16:20` → 已重编；壳进程 `musedesk-desktop.exe` PID 28552 存活。仓外 `verify-shell/`：`run19_embed_layout.mjs` 18:11（11574 B，279 行）、`run19.run3.out` 18:18:24（1530 B，11 行）、`run19.out` 18:18:35（1523 B，11 行）、`winrect.py` 18:09（756 B）、`movewin.py` 18:09（1630 B）。

**独立执行清单**（只读：除 `REVIEW.md` 外未改任何文件、未 commit、未重跑壳 / run19 / cargo，未改文档 / 源码 / 测试 / 盘面）：

- `git status --short` / `git log -3` / `git diff --numstat` / `git diff --check` / 三文件 `git diff` 全文；三文件字节与 CRLF/LF/CR 计数；`stat` exe / main.rs / theater_cmds.rs。
- 通读 `main.rs` 全 532 行、`theater_cmds.rs` 全 350 行、`bot_cmds.rs:255-340`；`grep` 全桌面 crate 的 `show/hide/set_focus/activate_window/ensure_account_window/webview_windows/get_webview_window/set_position/set_size/inner_position/outer_position/LogicalPosition/LogicalSize/PhysicalPosition/PhysicalSize`。
- `rust/crates/musedesk-runtime/src/view_spec.rs:57-80`（`stage_screen_rect` 公式 / 注释）与 `tests/runtime_flow.rs:206-214`；`grep -c '#\[test\]'` 逐文件。
- 通读 `run19_embed_layout.mjs` 279 行、`run19.out` / `run19.run3.out` 各 11 行逐行编号，`winrect.py` / `movewin.py` 全文；`stat` 两 out 的 mtime。
- `%APPDATA%/com.musedesk.rust/accounts.json`（账号 id / name / url / active）与 `accounts/<id>/EBWebView/DevToolsActivePort`；只读 `python winrect.py MuseDesk muse-A muse-B` 当前窗口态。
- 两文档 `grep`（`97px` / `120 / 360` / `4 条失败` / `实际 outer` / `终跑` / `120/360/720` / `4 assertions` / `only the active account`）。

### 已核对（PASS）

| 项 | 事实 | 结论 |
|---|---|---|
| 编译 / API（`cargo build` 成功为已知事实，复审未重跑） | tauri 2.13.1：`PhysicalPosition<i32>` / `PhysicalSize<u32>` 可进 `set_position` / `set_size`；`inner_position()` / `outer_position()` 均返回 `PhysicalPosition<i32>`；`app.webview_windows()`（`Manager`）返回 `HashMap<String, WebviewWindow>`；`apps/desktop/Cargo.toml` 的 `tokio` 含 `time` 特性；`settle_stage` 里 `app.state::<AppState>()` 的 `State` 与 `MutexGuard` 都在 `.await` 前的块内用完，`tauri::async_runtime::spawn(settle_stage(handle))` 的 future 为 `Send + 'static`；`apply_stage_to_windows` / `settle_stage` 返回 / 忽略类型一致；`LogicalPosition` / `LogicalSize` 无残留引用 | PASS（exe mtime 晚于 main.rs） |
| 几何数学（client-to-client） | 实测边框（run19 S1）：账号窗 `aOs [596,162,1008,761]` ↔ 页 client `(604,163,992,752)` → 左 8 / 上 1 / 下 8（16×9，即 `inner - outer = (8,1)`）；普通主窗同样 (8,1)，旧 `outer_position()` 公式在普通态恰好抵消（S1–S4 旧值也对）；最大化主窗 client `(0,0)`、`inner 1920x1032` → 其 outer 为 `(-8,-8)`（DWM 隐形边框 8/8），旧公式 `(-8,-8)+(276,56)=(268,48)` 外层 → 账号 client `(268+8, 48+1)=(276,49)`，比 stage `(276,56)` 高 7px，与文档「(276,49) 高 7px」严丝合缝；新公式 `inner (0,0)+(276,56)` 目标 client `(276,56)`，`apply_rect` 减账号窗自身 `(8,1)` 得 outer `(268,55)` → client `(276,56)`，S5 实测 B/A client `(276,56,1632,964)` 一致 | PASS（修法在普通/最大化两态都成立） |
| 锁 / 竞态 | 读 `inner.stage` 都是短临界区（`main.rs:413-416`、`394-401`），不跨 `.await` 持锁；`stage_set_bounds` 先放锁再做窗口调用；`settle_stage` 每次 `sleep` 后重新 `lock()` 取最新 `inner.stage` 并重新 `screen_rect`（取主窗当前 `inner_position`），多次 `stage_set_bounds` 的新 stage 覆盖旧值；无死锁路径 | PASS（残留窄竞态见发现 8） |
| 逻辑边界 | `accounts_set_visible(false)` 仍把所有 `acct-*` 窗口 `hide()`（与旧版一致，无回归）；`visible=true` 只 show active、其余 hide（旧版对非 active 不动 → 残留可见，本次修掉）；`activate_account` 顺序 `apply_rect`（:260）→ `hide_other_account_windows`（:261）→ `show`（:262）→ `set_focus`（:263），`hide_other` 用 `account_label(keep)` 比较、不含自身；`apply_stage_to_windows` 遍历所有 `acct-*` 含隐藏窗，`screen_rect` 在 `main` 缺失时 `?` 向上 Err；隐藏窗上 `outer_position` / `inner_position`（GetWindowRect / ClientToScreen）仍有效，且每窗错误 `let _` 容忍抖动 | PASS（除发现 1/8） |
| 回归面 | `theater_cmds.rs:8` 仍 `use crate::{apply_rect, ensure_account_window, screen_rect, AppState}`，三函数签名 / `LogicalRect` 类型未变，`theater_cmds.rs:96` 调用点不受影响；`bot_cmds.rs` 无几何调用；runtime 零 diff（`stage_screen_rect` 公式与 3 条单测不动） | PASS（无编译 / 语义回归） |
| 调用点清点 | 全桌面 crate 没有别处直接对账号窗口 `set_position` / `set_size`；`WebviewWindowBuilder` 的 `.position(rect.x, rect.y)`（outer 语义）/ `.inner_size(rect.width, rect.height)`（inner 语义）只在 `ensure_account_window`（`main.rs:120-127`），两个调用者（`main.rs:259-260`、`theater_cmds.rs:95-96`）都在 `show()` 前紧跟 `apply_rect` → **不存在未经 `apply_rect` 就被 show 的窗口**；builder 的 `.position` 拿 client 值只是隐藏初值偏差 (dx,dy)，show 前被 `apply_rect` 纠正（仅起「起隐藏初值」作用） | PASS（builder 语义成立；缺 `hide_other` 见发现 1） |
| run19 输出 ↔ 文档表 | `run19.out` 11 行：S1 `main [328,107,1280,820]`、`stage [276,56,992,752]`、`acctA [604,163,992,752]`、`visible ["muse-A"]`、`aOs [596,162,1008,761]`；S2 `acctB/acctA [604,163,992,752]`、`aVisible false`、`visible ["muse-B"]`；S3 `mainOs [377,83,1296,829]`、B/A `[661,140,992,752]`；S4 `mainOs [377,83,1380,880]`、`stage [276,56,1076,803]`、B/A `[661,140,1076,803]`；S5 `main [0,0,1920,1032]`、`stage [276,56,1632,964]`、B/A `[276,56,1632,964]`；S6 `main [385,84,1364,871]`、`stage [276,56,1076,803]`、B/A `[661,140,1076,803]`；S7 `mainOs [320,106,1296,829]`、`stage [276,56,992,752]`、B/A `[604,163,992,752]`、`visible ["muse-B"]`；S8 `https://muse.ai/` / `ta:true`；末两行 `ASSERTIONS all passed` / `EXIT 0` — 与 `VERIFICATION.md:1320-1327` 表 S1–S7 逐项一致（S8、S4 inner 见发现 5） | 一致 |
| 两 out 先后 | `run19.run3.out` 18:18:24（首绿保存）先于 `run19.out` 18:18:35（复跑，脚本 `:15` 开跑即清空重写）；两文件前 8 行逐字相同，仅第 9 行 S8 不同（首绿标题 `Muse`/`Muse`，复跑 `聊天 — wendy`/`聊天 — haha`），都靠 `ta:true` + body 含「聊天」过（driver `:262` title 或 body） | 一致（归属正确） |
| 真账号盘面 | `accounts.json`：`muse-A`=`acct-1a28888b5ad-0`、`muse-B`=`acct-1a28888b60a-1`、`url https://muse.ai`、`activeAccountId acct-1a28888b60a-1`（S8 末态）；`accounts/<id>/EBWebView/DevToolsActivePort` 各自存在（63261 / 50527，两端口均 LISTENING）；只读 `winrect.py` 现测：`muse-B (596,162,1008,761) visible=true`、`muse-A (596,162,1008,761) visible=false`、`MuseDesk (320,106,1296,829) visible=true` — 与 S7 终态（B 叠 stage、A 同 rect 隐藏）一致 | 一致 |
| 测试计数 | `grep -c '#\[test\]'`：`p2_parity` 23 + `p3_flow` 13 + `p5_graph_edit` 4 + `p6_pool` 26 + `p7_kinds` 13 + `runtime_flow` 10 = **89**，与 `VERIFICATION.md:1329`「89 passed（23+13+4+26+13+10）」一致（未重跑 cargo，89 passed 为已知事实） | 一致 |
| 文档范围 / 缺口更新 | VERIFICATION `:1300-1332` 新节 + `:1335` 缺口第一条（真壳产品流程只对 mock；真站只验了嵌入几何与登录态、`bot_chat` 等真实站冒烟未跑）；README `:108-116` Stage geometry（client to client / 所有 `acct-*` 含隐藏 / 只 active 可见 / settle）、`:725-746` Eleventh pass、`:755-756` Next 首条（真号已登、真站 `bot_chat` 冒烟待跑）— 与交办 6 点一致 | PASS（数值细节见发现 2–5） |

### 非阻断发现

1. **（低–中，遗漏调用点 / 文档过度声明）`theater_cmds.rs:86-100 activate_window` 仍会多窗同显** — `activate_window` 只 `ensure_account_window`（:95）→ `apply_rect`（:96）→ `win.show()`（:97）→ `win.set_focus()`（:98），不调用 `hide_other_account_windows`（它仍是 `main.rs:162` 的私有 `fn`，非 `pub(crate)`），也不改 `active_account_id`；调用者 `theater_cmds.rs:263`（`broadcast_prompt` 逐目标 activate）、`theater_cmds.rs:323`（`handoff_conversation`）与 `bot_cmds.rs:299`（`bot_chat` 真实项目步骤）每激活一个账号就多 show 一个窗口、跑完不隐藏 → 多账号项目 / 广播 / 接力后多个 `acct-*` 窗仍叠在舞台上（正是 P8.9 要消除的症状），`accounts_set_visible(true)` 只按 `active` show、能把这批非 active 再 hide，但 `activate_window` 显示后到下次切 tab 前一直可见。因此 `VERIFICATION.md:1308`「舞台同一时刻只显示活跃账号」与 `rust/README.md:113-114`「only the active account window is visible (`activate_account` and `accounts_set_visible(true)` hide the rest)」在 `bot_chat` / 广播 / 接力路径不成立。修：`hide_other_account_windows` 改 `pub(crate)`，在 `theater_cmds.rs:96` 后、`:97` 前调用（`bot_chat`/广播是否算「活跃」需产品口径，但单窗不变量应统一）。run19 只走 UI `activate` + tab，未覆盖此路径，故不阻断本次提交。

2. **（低，文档口径）`settle_stage` 的 120/360/720ms 是间隔而非累计时刻** — `main.rs:391-404` 是 `for ms in [120u64, 360, 720] { tokio::time::sleep(...).await; ... }` 三次连续 sleep，重贴时刻 = 调用后 **+120 / +480 / +1200 ms**；`VERIFICATION.md:1313`「再在 `120 / 360 / 720 ms` 后」与 `rust/README.md:115`、`:737`「at / after 120/360/720 ms」读起来像累计 +120/+360/+720ms。修：文档写「间隔 120/360/720ms（累计 120/480/1200ms）」，或代码改 `[120, 240, 360]` 让累计=文档。

3. **（低，实测数值归属错位）`VERIFICATION.md:1305` 的 97px / 16px 是挪动前的差值** — 挪 `+151,+59` 后 `B (796,216,1008,761)`、`A (548,173,1008,761)`：A 相对 B 露出的是**左侧 248px（796-548）与顶部 43px（216-173）**，底部不露出（A 底 173+761=934 < B 底 216+761=977）。97 / 16 是挪动前 `B (645,157)` vs `A (548,173)` 的差值（645-548=97；A 底 934 − B 底 918 = 16），与 `:1304`「(272,117)→(369,101) 量级」（Δx=+97、Δy=−16）和 `rust/README.md:729`「main had moved ~97px/16px」同一组数。修：把 97/16 移回挪动前那句，挪后改写为「左侧 248px / 顶部 43px」。

4. **（低，无留档 + 数字与现存证据不符）`VERIFICATION.md:1329` 三跑叙述** — 仓库与仓外都没有第 1、2 次构建的任何 `run19` 输出（`run19_embed_layout.mjs:15` 开跑清空 `run19.out`；现存只有 `run19.run3.out` 与复跑 `run19.out` 两份全绿）。（a）「4 条失败」：按现 driver（`run19_embed_layout.mjs:203-204` S4 两项、`221-222` S5/S5a 位置、`262` S8 标题）至少 5 条，与「4 条」对不上；（b）「实际 outer `+84/+51`」：断言比的是 `mainGeom` 的 `innerWidth/Height` 与 `stage` 宽高（`:203-204`），+84/+51 是 inner 增量（恰与 outer 增量同幅：outer `1296×829→1380×880`、inner `1280×820→1364×871`），不是 outer 实测；（c）「S8 隐藏页标题偶发变 `Muse`」：现存首绿 `run19.run3.out:9` 是 **A、B 两页**标题都 `Muse`（不只隐藏页 A），靠 body 含「聊天」过。修：（a）不写条数或标「现场读数、无留档」；（b）改「实际 inner（与 outer 同幅）+84/+51」；（c）改「标题偶发回落 `Muse`（A/B 均出现过）」。

5. **（低，表取值混用 / 推导值未注）`VERIFICATION.md:1318,1323,1327`** — 表头「终跑（第 3 次构建）」下 S8 写 `聊天 — wendy` / `聊天 — haha`，取自**复跑** `run19.out:9`；而 `:1315` 把「第 3 次构建首绿」另存为 `run19.run3.out`，其 `:9` 的 S8 是 `Muse`/`Muse`。另 S4 行「inner `1280x820→1364x871`」的 1364×871 不在 `run19.out:5`（该行只打 `mainOs`/`stage`/`acctB`/`acctA`，无 main inner），是由 OS `1380×880` 扣边框 16×9 推得，并由 S6 `run19.out:7` `main [385,84,1364,871]` 佐证。修：表头标「终跑（第 3 次构建复跑，`run19.out`）」，并注 `run19.run3.out` 的 S8 标题为 `Muse`；S4 inner 注「由 OS 扣边框推得，S6 复现」。

6. **（极低，文档漏记行为变化）`main.rs:375-377`** — `accounts_set_visible(true)` 对 active 窗口新增 `win.set_focus()`（:377）；`VERIFICATION.md:1309` 只写「只 `show()` 当前 active，其它一律 `hide()`」、`rust/README.md:113-114` 只写 hide the rest，均未提这行新增焦点转移（切回「账号」tab 会把焦点从主窗拿走）。修：文档补「active 同时 `set_focus()`」，或去掉该调用只 show。

7. **（极低，性能 / 无去抖）`main.rs:417-419`** — `stage_set_bounds` 每次调用都 `spawn(settle_stage)`，无代际 / 合并 / 取消；且 `stage` 是相对 client 的矩形，**主窗拖动时 `WindowEvent::Moved`（`main.rs:479-486`）也触发 `stage-relayout` → `reportStage()` → 同值 `stage_set_bounds`**（`app.js:1386`、`1397-1399`、`1083-1092`）：60Hz 拖动约 70 个并发任务存活（1.2s 窗口）× 每任务 3 轮 × 全部 `acct-*` 窗 × 每窗 4 次同步查询 + 2 次设置（`main.rs:85-96`）。功能上收敛（每轮重读最新 `stage` 与当前 `inner_position`），但拖动 / 连续 resize 有额外开销；后续可只保留最新 settle（原子代际 / 记录句柄）或同值 `stage` 合并。

8. **（极低，错误吞掉 + 窄竞态）`main.rs:150-157, 391-404`** — `apply_stage_to_windows` 对每窗 `let _ = apply_rect(&win, rect)`（:154）吞掉错误，`stage_set_bounds` 现在只在 `screen_rect`（main 缺失）时返 Err，单窗重贴失败无声（靠 settle 重试）；另多线程 tokio 下存在窄竞态：旧 settle 读到 `inner.stage = S_old` 后、到 `apply_rect` 前若新的 `stage_set_bounds(S_new)` 已写完并贴完，旧 settle 会把窗口贴回 `S_old`，直到新 settle +120ms 纠正（短暂闪动，最终收敛；「读 stage + apply」这一对无锁保护）。修：`Inner` 可加单调 `stage_ver`，apply 前重检；或接受 ≤120ms 瞬时回退。

9. **（极低，旧注释未同步）`rust/crates/musedesk-runtime/src/view_spec.rs:57-63`** — `stage_screen_rect` 注释仍写「The main window is frameless (`decorations(false)`), so its outer physical origin equals its client origin」，参数名仍是 `main_outer_physical`；P8.9 实测（最大化主窗 outer (-8,-8) vs client (0,0)，DWM 隐形边框 8/8）恰好证伪这句，现在 `main.rs:77` 传的是 `inner_position()`。runtime 未改（符合交办），建议仅改注释 / 参数名（`main_client_physical`）避免误导后续调用者；`tests/runtime_flow.rs:206-214` 的公式值不受影响。

### 未改 / 状态

`REVIEW.md` 仅第一行 `reviewed-by` 注释改为 rev24 + 本 § 追加（python 二进制写、纯 LF、写后复核 CR = 0）；未改 `VERIFICATION.md` / `rust/README.md` / `main.rs` / 任何源码 / 测试 / 仓外脚本 / 盘面，未 commit、未重跑壳 / run19 / cargo。`git status --short`：

```
 M REVIEW.md
 M VERIFICATION.md
 M rust/README.md
 M rust/apps/desktop/src/main.rs
```

### 主线程处理（rev24 之后，commit 前）

- **1（低–中，theater 路径多窗同显）— 已代码修**：`hide_other_account_windows` 改 `pub(crate)`，`theater_cmds.rs::activate_window`（`bot_chat` / `broadcast_prompt` / `handoff_conversation` 共用）在 `apply_rect` 之后、`win.show()` 之前调用它；`cargo check` / `cargo build -p musedesk-desktop --offline` 通过。该路径本身未在真壳单独驱动（run19 只走 `activate_account` 与 `accounts_set_visible`），属代码级修复。
- **7（极低，settle 无去抖）— 已代码修**：新增 `static LAYOUT_GEN: AtomicU64`，`stage_set_bounds` 每次 `fetch_add(1)` 得 `gen` 并传给 `settle_stage(app, gen)`；每轮 sleep 后若 `LAYOUT_GEN != gen` 立即 return，拖动时只保留最新代际的重贴循环。
- **9（极低，`view_spec.rs` 旧注释）— 已代码修**：`stage_screen_rect` 参数改名 `main_client_physical`，注释改为「client origin；最大化主窗外框 (-8,-8) ≠ client (0,0)，DWM 隐形边框 8/8 与普通 owned 窗 8/1 不同」；函数体未变，`tests/runtime_flow.rs` 不受影响（`cargo test -p musedesk-runtime --offline` 89 passed）。
- **2（低，settle 间隔 vs 累计）— 已文档修**：`VERIFICATION.md` 与 `rust/README.md` 均改为「间隔 120 / 360 / 720 ms（累计 +120 / +480 / +1200 ms）」。
- **3（低，97px/16px 归位错）— 已文档修**：两处都标明 97px/16px 是**挪动前**的错位读数，挪动 `+151,+59` 后 A 相对 B 左 248px / 顶 43px。
- **4（低，三跑叙述）— 已文档修**：改为「四跑」，前两跑注明 stdout 未留档；第 1 次构建写「4 条断言失败，起因三处（S4 误写 `+100/+60` 实际 `+84/+51`、S5 7px、S8 标题偶发 `Muse`）」，不再给与断言数不符的分解；第 3 次构建两跑绿、第 4 次构建（本次 rev24 修复后）两跑绿 `run19.out` / `run19.rerun.out`。
- **5（低，S8 复跑值 / 1364×871 推得）— 已文档修 + 一处更正**：表头改「第 4 次构建（含 rev24 修复）」，S8 行标 `聊天 — wendy` / `聊天 — haha` 并注首跑 A 标题为 `Muse`；`run19.rerun.out` 已留档。更正：S4 的 `1364×871` 并非由 OS 矩形扣边框推得——`run19_embed_layout.mjs` 的 S4 用 `mainGeom()`（主窗 CDP 读 `innerWidth/innerHeight`）断言 `m3.iw === m2.iw + 84` 等（:203-204），只是 S4 的 log 行没打 main、S6 log 行打了出来（`main [385,84,1364,871]`）；文档已注明 `main` 字段为 CDP 实测。
- **6（极低，`set_focus()` 漏记）— 已文档修**：两处均补「只 `show()` 当前 active 并 `set_focus()`」。
- **8（极低，错误吞 + 窄竞态）— 保留**：`apply_stage_to_windows` 仍 `let _ = apply_rect(...)`（靠 settle 重试）；旧 settle 读到旧 `stage` 的窄竞态已被 `LAYOUT_GEN` 缓解（代际变则 return），但「读 stage + apply」这一对仍无锁，接受 ≤120ms 瞬时回退，后续可加 `stage_ver`。

验证（rev24 修复后）：`cargo build -p musedesk-desktop --offline` ok（4m12s）；关掉旧壳 → 后台重启（`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--remote-debugging-port=0 --no-sandbox"`，主窗 CDP 55555，muse-B 62030）→ `node run19_embed_layout.mjs 55555` 两跑 `ASSERTIONS all passed` / `EXIT 0`（11 行，`run19.out` / `run19.rerun.out`），S1–S7 几何与第 3 次构建逐字一致。`VERIFICATION.md` / `rust/README.md` 仍 CRLF；本文件仍 LF（CR=0）。

## § rev25 — P8.10 真实 muse.ai 站点 bot_chat 冒烟（run20）复审

**结论：PASS with non-blocking findings**（0 阻断；两跑真站冒烟证据成立：`run20.museA.out` / `run20.museB.out` 各 7 行、`elapsed` 12190 / 18318 ms、bot/project id、10 条事件及其顺序、40 B 的 `bot-1.md` / `out-1.md`、`state.json` 的 `completed` / `dispatches 3` / 三 run 均 `done` attempt 1、`events.jsonl` 10 行均与盘面一致；`probeA.json` 与主窗端口 55555 也一致。但文档有 3 个非阻断发现需修，其中 2 个为中：**模型写的 `ARTIFACT...` 少了 `## ` 与 `- `，契约解析实际得到 `status: unknown`，并非 `status: DONE`**；README 把驱动没有断言的项写成断言；多处旧句仍称真站冒烟未跑 / 回复选择器未跑，与新节自相矛盾。另附 3 条低 / 极低脚本与留档说明项）

### 范围

HEAD `bff1b37`（P8.9，rev24 之后已提交）。`git status --short`：` M VERIFICATION.md`、` M rust/README.md`（本轮仅此两文件，`REVIEW.md` 复审前干净）；`git diff --numstat`：`15/1 VERIFICATION.md`、`21/1 rust/README.md`；`git diff --check` 无输出（exit 0）。`VERIFICATION.md` 169610 B（LF 1380 / CR 1380，维持纯 CRLF）；`rust/README.md` 69898 B（LF 828 / CR 828，维持纯 CRLF）；`REVIEW.md` 改前 311980 B、LF 1554、CR 0。产品源码 / 测试零 diff（`git status` 无源码），符合「未改源码、未重编」。

**独立核对清单**（只读；除 `REVIEW.md` 外未改任何文件、未 commit、未重跑壳 / run20 / probe）：

- `git status --short` / `git log -3` / `git diff --numstat` / `git diff --check` / 两文档 diff 全文与字节 / 行尾计数。
- 通读 `verify-shell/run20_real_bot_chat.mjs`（121 行）、`run20.museA.out` / `run20.museB.out`（各 7 行逐行）、`probe_real_dom.mjs`（18 行）、`probeA.json`；`stat` 脚本 / 两留档 / `run20.out` 的 mtime 与创建时间。
- 读 `%APPDATA%/com.musedesk.rust/workspace/projects/proj-1a288fa023c-0/` 与 `proj-1a288fa5bd4-1/` 的 `artifacts/bot-1.md`、`artifacts/out-1.md`（`cat -A` + 字节数）、`events.jsonl`（10 行类型/taskId）、`state.json`（runs 状态 / attempt / output.status / dispatches / completed）。
- 读 `%LOCALAPPDATA%/com.musedesk.rust/EBWebView/DevToolsActivePort`、两账号的 `DevToolsActivePort`、`tasklist` 中 `musedesk-desktop.exe`、`rust/target/debug/musedesk-desktop.exe` 与源码 mtime。
- 读源码核对机制：`musedesk-core/src/contract.rs`、`prompt.rs`；`musedesk-runtime/src/theater.rs`、`theater_scripts.rs`、`executor.rs`；`apps/desktop/src/bot_cmds.rs`、`theater_cmds.rs`；`musedesk-runtime/src/handoff.rs`。

### 已核对（PASS）

| 项 | 事实 | 结论 |
|---|---|---|
| 留档与表列数字 | `run20.museA.out` / `museB.out` 各 7 行；`prep` 的 botId/projectId/prompt、`project_start.elapsedMs` 12190 / 18318、`res.ok=true` / `status=completed`、`final.status=completed` / `dispatches=3` / `runs` 三键 `[done,1,""]` / events 10 / artifacts `["out-1.md","bot-1.md"]` / texts 与 `reply` 均与 `VERIFICATION.md:1340-1341` 表和 `:1343` 一致；README `12.19 s` / `18.32 s` 为 12190 / 18318 ms 的四舍五入（elapsed 由 500 ms 轮询量化） | 一致 |
| 项目产物盘面 | 两项目目录均有 `bot-1.md` 40 B、`out-1.md` 40 B（同跑两份逐字相同：A `PONG-P89\n\nARTIFACT\nstatus: DONE\nfiles: -`，B `PONG-B89\n\nARTIFACT\nstatus: DONE\nfiles: -`，无尾换行）、`events.jsonl` 10 行（`project.started` / in 2 / bot 3 / out 3 / `project.completed`）、`state.json` `completed:true`、`dispatches:3`、`maxDispatches:12`、三 run `state=done` `attempt=1`；`events.jsonl` 类型/taskId 顺序与 `VERIFICATION.md:961-963` 的 mock 事件序列逐项相同 | 一致（契约 status 见发现 1） |
| probe / 端口 / 构建 | `probeA.json`：`href https://muse.ai/`、`title Muse`、`compose:false`、`trigger:true`、`bubbles:6`、`textareas:1`，与文档引用值一致；主窗 `DevToolsActivePort` 首行 `55555`；壳进程 `musedesk-desktop.exe` PID 35524 存活；exe mtime 18:43 晚于 `main.rs` / `theater_cmds.rs` 18:33，本轮无源码 diff → 「真壳第 4 次构建，主窗 CDP 55555」成立 | 一致 |
| 驱动逻辑 | `run20_real_bot_chat.mjs:10-13` 读 `<port> <prompt> <account>` 并派生 `botName=real-bot-<X>`；`:27-35` 读 state、校验账号 `https://muse.ai`、`activate_account`；`:38-64` `create_bot`（同名复用）/ `create_project`（`input_text → bot_chat → output_file`，`maxDispatches:12`）；`:67-84` 不 await `project_start`，轮询 `window.__r20`（500 ms 间隔，上限 300 s）；`:87-117` 读 5 个命令并断言。整体与文档描述一致（断言项范围见发现 2，轮询上限见发现 5） | 一致（细节见发现 2/5） |
| 真站证明边界 | 运行成功本身证明 `wait_for_composer` 返回 true（`bot_cmds.rs:300-303` 否则 `Err`）、`inject_message` 写入并触发发送（失败会 `Err`，`:312-314`）、`extract_last_reply` 取到与 baseline 不同且连续两次一致的新回复（`bot_cmds.rs:315-341`，`REPLY_STABLE_POLLS=2`）、`finalize_reply` 落盘 artifact；`open_new_side_chat` 未断言、其他节点/场景未跑也已在「没证明的」列出（表述问题见发现 3/4） | 证明边界基本成立 |
| 每号各一次 | 项目目录仅 `proj-1a288fa023c-0` / `proj-1a288fa5bd4-1` 两份对应产物，仓外仅 `run20.museA.out` / `run20.museB.out` 两份留档，无复跑记录；文档「各一次」成立 | 一致 |

### 非阻断发现

1. **（中，文档与盘面相反）契约解析实际是 `status=unknown`，不是 `status: DONE`** — `VERIFICATION.md:1343` 写「runtime 要求模型附的契约块，模型照写，契约解析取到 `status: DONE`，节点 `done`」、`:1345` 写「契约解析与产物落盘正常」；`rust/README.md:765-769` 写「`ARTIFACT\nstatus: DONE\nfiles: -` contract block, parsed as `status: DONE`」并列入 `Proven ... contract parse`。事实：`musedesk-core/src/prompt.rs:14-22` 要求的是 `## ARTIFACT` + `- status: ...` + `- files: ...`；盘上两份 `bot-1.md` / `out-1.md` 实际文本缺 `## ` 与 `- `（`ARTIFACT\nstatus: DONE\nfiles: -`）；`contract.rs:24` `MARKER = "## ARTIFACT"`，`:46-57` 整行精确匹配找不到 marker，`:30-34` 传 `block=""` 给 `parse_status`，得到 `Unknown`（`:59-100` 的字符串兜底也只在 block 内找，block 为空）；两项目 `state.json` 的 `runs.bot.output.status` 均为 `"unknown"`、`out` 为整段原文、`files:[]`，节点仍 `done`（契约状态不决定节点成败）。因此「模型照写」「取到 `status: DONE`」「契约解析正常」均不成立。**建议主线程修**：
   - `VERIFICATION.md:1343` 原文「（runtime 要求模型附的契约块，模型照写，契约解析取到 `status: DONE`，节点 `done`）」→ 新文「（模型只写了 `ARTIFACT\nstatus: DONE\nfiles: -`，缺 runtime 要求的 `## ` 与 `- `；`parse_output_contract` 找不到 `## ARTIFACT` 标记 → `status=unknown`、`body` 为整段原文，`state.json` 的 `runs.bot.output.status` 即 `unknown`；节点 `done` 不受契约状态影响）」。
   - `VERIFICATION.md:1345` 原文「契约解析与产物落盘正常」→「产物落盘正常（`bot-1.md` / `out-1.md` 各 40 B）；契约解析未命中（`status=unknown`）」。
   - `rust/README.md:765-768` 原文「reply text was `PONG-P89` / `PONG-B89` plus the requested `ARTIFACT\nstatus: DONE\nfiles: -` contract block, parsed as `status: DONE`.」→「reply text was `PONG-P89` / `PONG-B89` plus `ARTIFACT\nstatus: DONE\nfiles: -`; the model omitted the requested `## ` and `- ` markers, so `parse_output_contract` found no `## ARTIFACT` marker and recorded `status: unknown` (node still done).」
   - `rust/README.md:769` 的 `contract parse` 从 Proven 移除或改「contract parse missed (`status: unknown`)」。

2. **（低，把未断言项写成断言）README 断言行超出驱动实际检查** — `rust/README.md:761-763` 写驱动断言「`completed` / 3 dispatches / 10 events / in·bot·out done at attempt 1 / `bot-1.md` + `out-1.md` non-empty」；`verify-shell/run20_real_bot_chat.mjs:110-116` 实际只断言 `status === "completed"`、`dispatches === 3`、`events.length === 10`、三 run 的 `state === "done"`（`f.runs[k][0]`，不校验 `attempt`）、`artifacts` 含 `out-1.md`（不含 `bot-1.md` 校验）、`out-1.md` trim 后非空（不含 `bot-1.md` 非空校验）；同文件头注释 `:3-4` 也写「artifacts 含 bot-1.md 与 out-1.md / out-1.md 非空」与代码不符。盘面（`state.json` / artifacts）确实为 attempt 1 且 `bot-1.md` 非空，故结论本身没错，只是断言描述不实。建议二选一：驱动补 `attempt === 1`、`bot-1.md` 存在与非空三项断言（并改头注释）；或 README 改「assert completed / 3 dispatches / 10 events / in·bot·out state done / `out-1.md` present and non-empty (attempt 1 and `bot-1.md` non-empty observed in state/output, not asserted)」，头注释同步。

3. **（中，旧说法残留 / 自相矛盾）文档仍有「真站未跑」「回复选择器未跑」旧句** — (a) `VERIFICATION.md:1332` 末尾仍写「真实站 `bot_chat` 冒烟尚未跑。」，紧邻 `:1334` 新节即两号已跑；同句「三次重编」也与本节「第 4 次构建」不一致。(b) `rust/README.md:806-807` 仍写「Real-shell coverage is still a local mock page (`verify-shell/mock_muse.py`): the real muse.ai DOM (`open_new_side_chat`, reply selectors, scrolling) is only exercised by the runtime script tests.」，与 `:758-774` Twelfth pass 及 run20 矛盾。(c) `VERIFICATION.md:1345` 已写「`extract_last_reply` 从真站气泡 … 取到 … 新回复」，但 `:1346` 又写「侧栏滚动与回复选择器未跑」、`:1351` 又写「真实站点的侧栏新建 / 滚动 / 回复选择器只在 runtime 的脚本单测层面验证过」；`rust/README.md:768-769` 把真站 reply extraction 列入 Proven，` :773-774` 和 `:785-786` 又把「reply selectors」列入 unrun——「回复选择器」所指范围未界定，两句互斥。**建议主线程修**：
   - `VERIFICATION.md:1332` 删去「真实站 `bot_chat` 冒烟尚未跑。」或改为「真实站 `bot_chat` 冒烟见第十二轮。」（顺手把「三次重编」改「四次构建」或去掉次数）。
   - `rust/README.md:806-807` 原文 →「Real-shell coverage for `bot_pool` / `merge_judge` / `subgraph` / concurrency / cancel is still a local mock page (`verify-shell/mock_muse.py`); on the live muse.ai DOM only the `bot_chat` smoke (`run20`, Twelfth pass) has run: composer wait/write/send + reply extraction. Still unrun: whether `open_new_side_chat` opens a new side-chat panel, side-chat scrolling, and the other node kinds/behaviours.」
   - `VERIFICATION.md:1346` 末尾「侧栏滚动与回复选择器未跑」→「侧栏滚动（以及旁聊切换后的其它回复选择器）未跑」；`:1351` 改为「真实站点的侧栏新建 / 滚动 / 旁聊回复选择器只在 runtime 的脚本单测层面验证过（`extract_last_reply` 本体已在第十二轮真站跑通）」，或按实际所指删去「回复选择器」。
   - `rust/README.md:773-774` / `:785-786` 同步：若指 `extract_last_reply` 就删去 reply selectors；若指旁聊侧栏选择器就写明「side-chat-specific reply selectors」。

4. **（低，`open_new_side_chat` 表述把未记录的返回值写成观察值）** — `VERIFICATION.md:1346` 写「脚本会点 trigger（返回 `trigger`）」、`rust/README.md:770-772` 写「so the script clicks the trigger and returns `trigger`; the message went into the current conversation」。事实：`theater_cmds.rs:146-158` 的 `open_new_side_chat` 最多循环 3 次，每次 `NEW_SIDE_CHAT_SCRIPT`（`theater.rs:17-36`）返回 `trigger` 时等 `SIDE_CHAT_SETTLE_MS=450 ms`（`handoff.rs:14`）再试，只有出现 `compose` 才返回 true，3 次都是 `trigger` 返回 false；驱动 `run20_real_bot_chat.mjs` 从未记录该返回值；`probeA.json` 只是跑前静止态（`compose:false, trigger:true`）。所以只能确定「首次会走 trigger 分支、最多点/重试 3 次」，不能确定最终返回 `trigger` 或 `false`；「消息进了当前对话」也是由未证明新面板推断。建议改为「静止 DOM 上首次会点 `hatch-chat-switcher-trigger`（`open_new_side_chat` 最多重试 3 次×450 ms，返回值未记录、驱动未断言），因此新旁聊面板是否打开未证明；回复仍从当前页气泡抽取」。若需证据，驱动可额外 `console.log`/记录 `new_side_chat` 返回或断言新面板/会话出现。

5. **（低，驱动的 300 s 轮询上限小于 worst case）** — `verify-shell/run20_real_bot_chat.mjs:77-84` 轮询 `window.__r20` 上限 300 s，而壳侧 `bot_cmds.rs:270` `REPLY_TIMEOUT_MS=240_000`（单次 attempt），runner 的超时错误在 `executor.rs:439-442` 走 `NodeFail::retryable`，节点 `maxAttempts=2`：最坏约 2×240 s 回复等待 + composer 等待（`handoff.rs:12-16`：HANDOFF 15 s + SIDE_CHAT_SETTLE 2×450 ms + SIDE 4 s）> 480 s。超时后循环退出时 `res` 仍为 `null`，`:84` 会把它记成 `[start] project_start failed: null`，与壳侧失败混在一起。建议把上限提到 ≥540 s（或单独判定 `res===null` 并标注「poll timeout 300 s」，不要报成 `project_start failed`）。

6. **（极低，留档被清空未写明 + A 跑是参数化前版本）** — `run20_real_bot_chat.mjs:15` 每次启动 `fs.writeFileSync(outPath,"")` 清空 `run20.out`，`run20.museA.out` / `museB.out` 靠手动 copy 留档，文档只写「输出即时 append 到 `run20.out`（每跑 7 行；A 跑留档 `run20.museA.out`，B 跑 `run20.museB.out`）」，未说会清空/手动 cp；当前 `run20.out` 内容为 B 跑（2158 B，mtime 19:47:36.96）。时间线：A `project_start` 结束 `19:47:07.643`；`run20_real_bot_chat.mjs` mtime `19:47:13.117`（Birth 19:46:53.8）；`run20.museA.out` Birth/Modify `19:47:16.86`；B 项目 `startedAt` `19:47:18.628`、结束 `19:47:36.55`；`run20.out` `19:47:36.96`；`run20.museB.out` `19:47:37.06`。即 A 跑发生在加上 `process.argv[4]` 账号参数化与 `botName` 的编辑之前（参数化后 B 才跑），文档把两跑都写成现行 `<port> <prompt> <account>` 驱动且未注明；因 A 的默认值（55555 / PONG-P89 / muse-A / real-bot-A）与留档一致，内容不冲突。建议补一句「A 跑为参数化前版本（默认参数相同），B 跑为参数化后版本；`run20.out` 每跑清空、两份 muse*.out 为手动 copy」，或重跑一次 A 留档；脚本也可每跑写独立文件或 `appendFileSync` 前记录 run 头。

### 未改 / 状态

`REVIEW.md` 仅第一行 `reviewed-by` 注释改为 rev25 + 本 § 追加（python 二进制写、纯 LF、写后复核 CR = 0）；未改 `VERIFICATION.md` / `rust/README.md` / 任何源码 / 测试 / 仓外脚本 / 盘面，未 commit、未重跑壳 / run20 / probe。`git status --short`：

```
 M REVIEW.md
 M VERIFICATION.md
 M rust/README.md
```

### 主线程处理（rev25 之后，commit 前）

6 条全部处理，并因改驱动（超时 / 按账号留档 / 补断言）重跑了两遍真号冒烟，文档数字换成复跑值：

- **1（中，契约解析实际 `unknown`）— 已改文档 + 驱动记录**：`VERIFICATION.md` 第十二轮与 `rust/README.md` Twelfth pass 都改为「模型回 `ARTIFACT\nstatus: DONE\nfiles: -`，漏了 `## ` / `- `，`state.json` 的 `runs.bot.output.status = "unknown"`；节点仍 `done`，原文原样进 `out-1.md`」，不再写「解析取到 status: DONE」；驱动 `final` 的 `runs` 元组加了第 4 项 `(v.output && v.output.status) || ""` 并打印 `contract:`，文档注明该项只记录不断言。
- **2（低，README 把未断言项写成断言）— 已补断言 + 改文档**：驱动现在对 `in/bot/out` 各断言 `state === "done"` 与 `attempt === 1`，对 `bot-1.md` 与 `out-1.md` 各断言存在且非空（删掉原先只查 `out-1.md` 的写法）；两文档按「断言列表 / 只记录项」重写。
- **3（中，旧句自相矛盾）— 已改文档**：`VERIFICATION.md` 第十一轮末句「真实站 `bot_chat` 冒烟尚未跑」改为「（`bot_chat` 真站冒烟见第十二轮）」；「未验证 / 已知缺口」第一条改成第十一/十二轮结果 + 真站 `bot_pool`/`merge_judge`/`subgraph`/并发/取消与 `open_new_side_chat` 未断言；`rust/README.md` 的 `Next (P7+)` 第一条与 `Real-shell coverage is still a local mock page` 一条按「`bot_chat` 回复抽取已在真站跑过，其余仍只见于脚本单测」重写。
- **4（低，`open_new_side_chat` 观察值是推断）— 已改文档**：两处都改成「静止时无 `hatch-chat-compose`、有 `hatch-chat-switcher-trigger`；脚本会点 trigger（最多 3 次 × 450ms），但返回值未记录、未断言新面板/新会话出现；只能确认之后 `wait_for_composer` 找到输入框（页面本就有 1 个 `textarea`）、消息发出并取到回复」。
- **5（低，轮询上限 300s）— 已改驱动**：`while (Date.now() - t0 < 560_000)`（> 2×`REPLY_TIMEOUT_MS` 240s + composer 等待），驱动头注释与两文档同步写 560s。
- **6（极低，留档靠手动 cp / 参数化时间线）— 已改驱动**：每次跑直接写 `run20.<accountName>.out`（先清空、每行 append、7 行）；旧 `run20.out` / `run20.museA.out` / `run20.museB.out` 已删，表里两行与 `run20.muse-A.out` / `run20.muse-B.out` 对应，文档注明早先两跑（12190 / 18318 ms，旧驱动）被复跑取代、留档已删。

复跑证据（改后驱动，`run20.muse-A.out` / `run20.muse-B.out` 各 7 行）：A `proj-1a289020880-2`、`real-bot-A`(`bot-1a288fa020f-0`)、`elapsedMs` 16768、`completed`/`dispatches 3`/`events 10`/三 run `["done",1,""]`（bot 第 4 项 `unknown`）、`artifacts ["out-1.md","bot-1.md"]`、两 `.md` 40 B `PONG-P89\n\nARTIFACT\nstatus: DONE\nfiles: -`；B `proj-1a2890264df-3`、`real-bot-B`(`bot-1a288fa5bcc-1`)、`elapsedMs` 9126、同样全绿，文本 `PONG-B89…`。两跑 `ASSERTIONS all passed` / `EXIT 0`。未改源码未重编。`VERIFICATION.md` / `rust/README.md` 仍纯 CRLF；本文件纯 LF（CR=0）。

## § rev26 — P8.11 真站契约解析修复（裸 `ARTIFACT` 行）复审

**结论：PASS with non-blocking findings**（0 阻断：`contract.rs` 的回落实现最小、`## ARTIFACT` 仍优先、`missing_contract_is_unknown` 仍 `Unknown`、mock 路径不变；`cargo test` 32 / 89 重跑一致；真壳第 5 次构建（exe mtime 21:15:33 晚于 `contract.rs` 21:11:54）、主窗 CDP 51183 与 `run20.muse-A.out` / `run20.muse-B.out`（各 8 行）及两项目盘面（`status=done`、`out-1.md` 仅正文 8 B、`bot-1.md` 40 B 原文）全部对上；假回复如实写作「推断（未证实）/ 未修」。5 条非阻断：`parse_diff` 在真站渲染路径仍必为 `None` 且未记入缺口（中）、裸 `ARTIFACT` 首行误判会截断正文（低）、3 条新测试只有 1 条能打死旧实现且缺 CRLF 用例（低）、假回复的 7627 ms / `hasPong:false` / 6 气泡没落进所引 flake JSON（低）、第十二轮小节头与现留档轮次表述易混（极低））

### 范围

HEAD `a51b927`（P8.10，rev25 之后已提交）。`git status --short`：` M REVIEW.md`、` M VERIFICATION.md`、` M rust/README.md`、` M rust/crates/musedesk-core/src/contract.rs`、` M rust/crates/musedesk-core/tests/graph_flow.rs`（本轮复审只改 `REVIEW.md`，不改其他文件、不 commit）。`git diff --numstat`：`23/2 VERIFICATION.md`、`29/7 rust/README.md`、`9/1 rust/crates/musedesk-core/src/contract.rs`、`33/0 rust/crates/musedesk-core/tests/graph_flow.rs`；`git diff --check` 无输出（exit 0）。行尾（python 字节计数）：`contract.rs` 4255 B（LF 135 / CR 0，工作区纯 LF；`core.autocrlf=true` 故 git 提示下次 touch 转 CRLF）、`graph_flow.rs` 38962 B（LF 1105 / CR 0）、`VERIFICATION.md` 174178 B（LF 1401 / CR 1401，维持纯 CRLF）、`rust/README.md` 72851 B（LF 860 / CR 860，维持纯 CRLF）；`REVIEW.md` 改前 330396 B、LF 1626、CR 0。

**独立核对清单**（只读；除 `REVIEW.md` 外未改任何文件、未 commit、未 stash、未重启壳）：

- `git diff --stat` / `--numstat` / `--check`、`git status --short`、`git log -3`；`contract.rs` / `graph_flow.rs` diff 全文与 `git show HEAD:...contract.rs` 旧实现；`VERIFICATION.md` / `rust/README.md` diff 全文与第十三轮段。
- 重跑 `cargo test -p musedesk-core --offline`（32 passed）与 `cargo test -p musedesk-runtime --offline`（89 passed = 23+13+4+26+13+10）。
- 读 `verify-shell/run20_real_bot_chat.mjs` 全文、`run20.muse-A.out` / `run20.muse-B.out`（各 8 行、2160 B）、`run20.muse-A.flake.json`（537 B）、`probe_bubble.mjs`（19 行）并只读跑 `node probe_bubble.mjs acct-1a28888b5ad-0`。
- 读三项目 `proj-1a2894c6ab8-1` / `proj-1a2894caeee-2` / `proj-1a2894b9521-0` 的 `state.json`、`events.jsonl`、`artifacts/bot-1.md`、`artifacts/out-1.md`（字节 + repr）。
- 读 `%LOCALAPPDATA%/com.musedesk.rust/EBWebView/DevToolsActivePort`、`curl -s http://127.0.0.1:51183/json/version`、`tasklist`、exe 与源码 mtime。
- 读 `musedesk-core/src/contract.rs`、`musedesk-runtime/src/executor.rs:1435-1470` 核对 `BotChat` 输出 `out=contract.body` 与 artifact 落 `contract.raw`。

### 已核对（PASS）

| 项 | 事实 | 结论 |
|---|---|---|
| `contract.rs` 实现 | `:24-28` `MARKER="## ARTIFACT"` 保留，新增 `RENDERED_MARKER="ARTIFACT"` + 3 行注释（`<h2>ARTIFACT</h2>`、innerText 丢 `## ` 与 `- `，与 probe 实测 HTML 一致）；`:50-52` `find_marker` 先 `## ARTIFACT` 再裸行；`:54-65` `find_marker_line` 用 `split_inclusive('\n')` + `trim().eq_ignore_ascii_case(marker)`，`after = offset + line.len()` 含行尾换行；`:67-114` `parse_status` / `parse_files` 原有 `trim_start_matches('-')`，裸 `status: DONE` / `files: -` 与 `- status:` / `- files:` 都能吃；`parse_diff` `:116-135` 未动 | 实现与文档一致（边界见发现 1/2/3） |
| 契约兼容 | `parses_output_contract_block` / `parses_needs_input_and_blocked` / `missing_contract_is_unknown` 仍过（`:653-651` 原有 3 条）；`parse_output_contract` 在命中 marker 时 `body = text[..start].trim()`、`block = &text[after..]`；mock 页回显原始 `## ARTIFACT` 文本走 `MARKER` 分支不受影响 | 兼容成立 |
| 测试重跑 | `cargo test -p musedesk-core --offline` 32 passed（含 6 条 contract 测试）；`cargo test -p musedesk-runtime --offline` 89 passed（23+13+4+26+13+10），与文档「32 / 89」一致 | 数字一致 |
| 驱动与 `.out` | `run20_real_bot_chat.mjs` 末尾 `log("contract:", { bot: f.runs?.bot, out: f.runs?.out })`，`runs` 元组 `[v.state, v.attempt, v.error \|\| "", (v.output && v.output.status) \|\| ""]`；`run20.muse-A.out` / `run20.muse-B.out` 各 8 行、2160 B：`prep.projectId` `proj-1a2894c6ab8-1` / `proj-1a2894caeee-2`、`elapsedMs` 9128 / 9138、`contract: {"bot":["done",1,"","done"],"out":["done",1,"",""]}`、`reply` 与 `texts` 逐字一致、`ASSERTIONS all passed` / `EXIT 0` | 与 `VERIFICATION.md:1360-1365` 表、README 一致 |
| 盘面项目 A/B | 两 `state.json`：`runs.bot.state=done`、`attempt=1`、`output.status="done"`、`out="PONG-P89"` / `"PONG-B89"`、`files=[]`、`diff=null`、`raw` 40 字符；`artifacts/bot-1.md` 40 B 原文（无尾换行）、`artifacts/out-1.md` 8 B 仅正文（无尾换行）；`events.jsonl` 10 行顺序 `project.started → dispatched/completed(in) → dispatched/artifact/completed(bot) → dispatched/artifact/completed(out) → project.completed`；`dispatches=3`、`completed=true` | 一致（「`out-1.md` 仅正文」成立） |
| 假回复项目 | `proj-1a2894b9521-0`：`state.json` `runs.bot.output.status="unknown"`、`out=raw="好，记下了：zmin20133 也是你的号，以后它的安全提醒我就不问了。"`（88 B）、`bot-1.md` / `out-1.md` 均 88 B 同文；`run20.muse-A.flake.json`（537 B，mtime 21:17:29）内容与 state 相符；项目时间戳 1797599761712 早于 A 绿 1797599816391、B 绿 1797599833854，顺序「同轮第一次 muse-A」成立；文档两处都写「推断（未证实）」+「未修，列为下一步」，未当作已修 | 一致（引用证据字段见发现 4） |
| 运行态 / 构建 | `DevToolsActivePort` 首行 `51183`；`curl http://127.0.0.1:51183/json/version` 返回 `Edg/154.0.4258.62` + `webSocketDebuggerUrl`；`tasklist` 有 `musedesk-desktop.exe` PID 28864；`musedesk-desktop.exe` mtime `21:15:33.4` 晚于 `contract.rs` `21:11:54.2`、早于两 `.out`（21:17:05.5 / 21:17:23.0） | 「第 5 次构建 / 主窗 51183」与盘面一致（构建次数本身无日志可查） |
| 真站 DOM 复核（只读 probe） | `node probe_bubble.mjs acct-1a28888b5ad-0`（只 `querySelectorAll` + 读 `innerHTML/innerText/textContent`，末尾 `process.exit(0)`）：当前页 `count:1`，`html` 含 `<p>PONG-P89</p><h2 …>ARTIFACT</h2><ul …><li>status: DONE</li><li>files: -</li></ul>`，`innerText="PONG-P89\n\nARTIFACT\nstatus: DONE\nfiles: -"`，`textContent="PONG-P89ARTIFACTstatus: DONEfiles: -"` | 裸 `ARTIFACT` 行与文档所述渲染形状逐字一致 |
| 文档口径 | 第十二轮 `VERIFICATION.md:1341-1345` 已改写成「模型漏 `## ` / `- ` → `unknown`、节点仍 `done`」；第十三轮 `:1348-1367` 与缺口第一条 `:1371`、README `:758-813`（Twelfth/Thirteenth/Next）与新事实对齐：32/89、9128/9138 ms（README 9.13 s / 9.14 s 为四舍五入）、两项目 id、`contract:` 元组、`out-1.md` 只含正文、假回复「inferred (not proven) / not fixed yet」 | 一致（小表述见发现 5） |

### 非阻断发现

1. **（中，渲染后 `diff` 仍拿不到 + 缺口未记档）** `musedesk-core/src/contract.rs:116-135` 的 `parse_diff` 要求原文里有一整行以 ```` ```diff ```` 开头、以 ```` ``` ```` 收尾；真站把 markdown 围栏代码块渲染成 `<pre><code>`，`extract_last_reply_script` 读 `el.innerText` 后围栏行整体丢失，因此真站回复即便带 diff，`parse_diff(block)` 与 `parse_diff(text)`（`:40`）都会返回 `None`。本轮只修了 status/files，`VERIFICATION.md:1348-1367` / `rust/README.md:782-797` 与「未验证 / 已知缺口」列表都没提 `diff`，容易被读成「真站契约解析已整体修好」。**建议**：在两文档第十三轮段与缺口第一条各加一句「innerText 渲染丢 ```` ```diff ```` / ```` ``` ```` 围栏 → `parse_diff` 在真站必为 `None`（`output.diff` 字段空），body/status/files 正常」；Next 记「真站 diff：按渲染后 DOM 结构（`pre code` 文本 / `---`/`+++` 头）或改读 DOM 原始 markdown 解析」，需要时补一条渲染形态的 parse_diff 单测。

2. **（低，裸 `ARTIFACT` 行误判会截断 body / 误取第一处）** `contract.rs:50-52` + `:54-65`：整行 trim 后忽略大小写等于 `ARTIFACT` 即认，且取文中**第一处**。两种现实边缘：(a) 模型正文写了一节标题「ARTIFACT」（渲染后同样是裸 `ARTIFACT` 行），后面再附真正的渲染契约（也是裸行）→ marker 落在正文标题上，`body` 被截短，`block` 从正文后半段开始，`parse_status` 还会走 `:86-95` 的 `block.to_ascii_uppercase().contains("DONE")` 兜底从正文里猜状态；(b) 回复以单行 `ARTIFACT` 结尾（最后一行无换行）→ `after == text.len()`，`block=""`，`body` 丢掉这个词、`status=Unknown`。现网风险不高的依据：`prompt.rs:14-22` 要求模型只在末尾附契约，且真站实测回复只有末尾一处 `ARTIFACT`。**建议**：对 `RENDERED_MARKER` 取**最后一处**匹配（或要求其后的 1–2 个非空行里有 `status:` / `files:` 才认），并补两条单测（正文标题 `ARTIFACT` + 尾部契约；结尾单行 `ARTIFACT`）。

3. **（低，新测试的杀伤力与 CRLF 覆盖）** `graph_flow.rs:653-684` 的 3 条新测试里，只有 `parses_rendered_contract_without_markdown_markers`（`:653-669`）在旧实现（`HEAD` 的 `find_marker` 只认 `## ARTIFACT`）上会失败（实际得 `Unknown`、`body` 整段）；`bare_artifact_inside_a_sentence_is_not_a_marker`（`:671-676`）与 `real_marker_wins_over_a_bare_artifact_line_in_the_body`（`:678-684`）在旧实现上照样绿——它们是新实现的优先级/边界守卫，不是回归测试，文档写「+3 tests」没错，但别读成「3 条都钉住了这个 bug」。另外 `split_inclusive('\n')` 的行带 `\r`，`:57` `trim()` 会去掉、`:59` `after` 落在 `\r\n` 之后、`:35` `text[..start]` 也安全，CRLF 行为正确但全无单测。**建议**：加一条 `\r\n` 换行的渲染契约测试（`PONG\r\n\r\nARTIFACT\r\nstatus: DONE\r\nfiles: -`），如需防回归可在旧实现上确认第 1 条会红。

4. **（低，假回复引用的三个数字没落在所引文件里）** `VERIFICATION.md:1367` 与 `rust/README.md:794-797` 把 `7627 ms`、`hasPong:false`、`页面 6 个气泡` 都挂在「证据存 `verify-shell/run20.muse-A.flake.json`」名下，但该 JSON（537 B）只有 `project / status / dispatches / bot{state,attempt,status,out} / events / eventTypes / artifacts`，没有 `elapsedMs`、`hasPong`、气泡计数；`state.json` 里 `startedAt == finishedAt`（冻结时间戳）也推不出 7627 ms；flake JSON mtime 21:17:29 晚于两绿跑（21:17:05 / 21:17:23），flake 项目目录为 21:16；`hasPong` 只在未留档输出的 `probe_threads.mjs:15` 里。**建议**：把 `elapsedMs` / `hasPong` / `bubbles` 补进 flake JSON（或文档注明这三个数来自当次终端回显、未单独落档），别把整句都标成 flake.json 证据。

5. **（极低，第十二轮小节头与现留档轮次易混）** `VERIFICATION.md:1336` 开头仍写「（真壳第 4 次构建，主窗 CDP 55555）」，行尾才括注「当前留档是第十三轮复跑」（8 行 / 第 5 次构建 / 51183）；`run20.muse-A.out` / `-B.out` 已是 13 轮 8 行档。README `:765-768` 已把「7 lines then … now hold the Thirteenth-pass reruns, 8 lines」写清。**建议**（可选）：`VERIFICATION.md:1336` 改成「（第十二轮：第 4 次构建 / 55555 / 7 行；当前留档为第十三轮第 5 次构建 / 51183 / 8 行）」。

### 未改 / 状态

`REVIEW.md` 仅第一行 `reviewed-by` 注释改为 rev26 + 本 § 追加（python 二进制读写、纯 LF、写后复核 CR = 0）；未改 `VERIFICATION.md` / `rust/README.md` / `contract.rs` / `graph_flow.rs` / 其他任何文件或盘面，未 commit、未 stash；仅重跑了 `cargo test`（只读验证）与只读 `probe_bubble.mjs`。`git status --short`：

```
 M REVIEW.md
 M VERIFICATION.md
 M rust/README.md
 M rust/crates/musedesk-core/src/contract.rs
 M rust/crates/musedesk-core/tests/graph_flow.rs
```

### 主线程处理（rev26 之后，commit 前）

6 条（1 中 / 4 低 / 1 极低）逐条处理，并按第 2 条收紧了实现、重编第 6 次构建、在真站重跑两个号：

- **1（中，`parse_diff` 真站拿不到 diff）— 已记入文档缺口**：`VERIFICATION.md` 第十三轮加「已知未修：`parse_diff` 只认 ```diff 围栏，真站渲染丢围栏 → `output.diff` 为 `None`」，「未验证 / 已知缺口」第一条并存两条未修（假回复、diff）；`rust/README.md` Thirteenth pass 与 `Next` 也各写一条（修法：抽取脚本从 `<pre><code class="language-diff">` 还原围栏，或解析器加渲染态回退）。
- **2（低，裸 `ARTIFACT` 取第一处会误切）— 已改代码 + 加测试**：`contract.rs::find_marker` 保持 `## ARTIFACT` 取第一处不变；回退改为 `marker_lines(text, RENDERED_MARKER)` 收集全部裸行，`.rev().find(|(_, after)| has_contract_fields(&text[*after..]))`——取**最后一处**且其后必须有 `status:` / `files:` 行（`has_contract_fields` 接受 `- ` 前缀与 `parse_status`/`parse_files` 认的大小写前缀）；句中的 `ARTIFACT`、正文里孤立一行无字段的 `ARTIFACT`、末尾单独一个 `ARTIFACT` 都不再算。新增测试 `bare_artifact_heading_without_contract_fields_is_not_a_marker`、`last_bare_artifact_with_fields_wins`、`crlf_rendered_contract_parses`。`cargo test -p musedesk-core --offline` 35 passed（原 29 + 6）；`cargo test -p musedesk-runtime --offline` 89 passed。
- **3（低，测试性质说明）— 已改文档**：两文档写明 6 条新测试里只有 `parses_rendered_contract_without_markdown_markers` 在旧实现上会失败（回归），其余五条是边界/优先级守卫；CRLF 已补测试。
- **4（低，flake 文件缺字段）— 已补**：`verify-shell/run20.muse-A.flake.json` 重写为两跑数组：`proj-1a2894b9521-0`（`elapsedMs 7627`，probe `hasPong:false, bcount:6`，注明该次探页输出当时未留档）与 `proj-1a2895336c2-0`（`elapsedMs 8117`，probe 指向 `probeA_after_flake.json`），`note` 说明 elapsed 来自驱动 stdout、hasPong/bcount 来自当时探页。
- **5（极低，第十二轮小节头仍写第 4 次构建 / 55555）— 已注**：第十二轮开头注明「当时为第 4 次构建、主窗 CDP 55555；现在 `run20.*.out` 留档已被第十三轮复跑覆盖」。

**重跑时的新证据（已写入两文档）**：第 6 次构建（`cargo build -p musedesk-desktop --offline` 1m06s；主窗 CDP 49389）muse-A 第一次又假回复（`proj-1a2895336c2-0`，8117 ms，返回旧气泡 `zmin20133…`、`status=unknown`），随后探页 `probeA_after_flake.json` 显示页面 5 个气泡、最后一个是 `PONG-P89 ARTIFACT status: DONE files: -`（`hasPong:true`）——**prompt 已发出且已被回复**，是回复抽取在真回复到达前拿旧气泡当了回复（此前第 5 次构建 `proj-1a2894b9521-0` 7627 ms 那次的探页 `hasPong:false` 只是当时回复尚未出现）。推断（未证实，文档如此写）：`open_new_side_chat` 连点 `hatch-chat-switcher-trigger` 最多 3 次把切换面板打开 → 气泡不可见 → `baseline = ""` → 面板关闭后旧气泡重新可见被当新回复。重试 muse-A 绿：`proj-1a28953d565-2` 10670 ms，contract `["done",1,"","done"]`，out `PONG-P89`；muse-B 绿：`proj-1a289535d67-1` 7621 ms，contract done，out `PONG-B89`；留档 `run20.muse-A.out` / `run20.muse-B.out`（各 8 行）现为这两跑。`VERIFICATION.md` / `rust/README.md` 仍 CRLF；本文件纯 LF（CR=0）。未 commit。


## § rev27 — P8.12 真站假回复守卫（before_bubbles）复审

**结论：PASS with non-blocking findings**（0 阻断：`before_bubbles` 确在 `inject_message` 前取、`reply_is_stale` 只把空值 / 等于 baseline / 命中发送前气泡 key 的候选判陈旧并 `stable = 0`，`candidate` / 超时 / 部分回复语义未变；失败退化空表不阻塞发送；`cargo test -p musedesk-desktop --offline` 复核 4 passed（2 旧 + 2 新）；第 8 次构建 exe mtime 晚于源码、主窗 CDP 57202 / PID 39624 存活、`run21.out`（5 行）/`run20.muse-A.out`/`run20.muse-B.out`（各 8 行）/`run20.muse-A.flake.json`/`probeA_after_flake.json` 与盘面 6 个项目对得上；`VERIFICATION.md` / `rust/README.md` 仍纯 CRLF、`REVIEW.md` 纯 LF。6 条非阻断：A1「页面仍带上一轮旧气泡」是未留档推断且与守卫已知文本限制 + A1 6.58 s 结果相抵（中）、`before_bubbles` 不截断导致 >32k 旧气泡在 baseline 致盲时仍漏拒（低）、`reply_key` 与 JS `\s` 空白集合微差（极低）、第十二轮段同一行留档轮次自相矛盾（极低）、测试描述「含旧气泡前缀」不实（极低）、第 8 次构建时长表述算术矛盾且第 7 次构建 / A1·A2·B1 无留档（极低））

### 范围

HEAD `57bde1a`（P8.11，commit 时间 2026-12-18T21:26:20+08:00）。复审前 `git status --short`：

```
 M VERIFICATION.md
 M rust/README.md
 M rust/apps/desktop/src/bot_cmds.rs
```

`git diff --numstat`：`31/3 VERIFICATION.md`、`35/11 rust/README.md`、`81/2 rust/apps/desktop/src/bot_cmds.rs`。`git diff --check` 无输出（exit 0；仅 git 对 `bot_cmds.rs` 提示「LF will be replaced by CRLF」，属 `core.autocrlf=true` 的正常提示，工作区保持原样 LF）。

行尾 / 字节（python 二进制计数，改动前）：
- `VERIFICATION.md` 180037 B，LF 1432 / CR 1432 / CRLF 1432（纯 CRLF）；
- `rust/README.md` 76431 B，LF 901 / CR 901 / CRLF 901（纯 CRLF）；
- `rust/apps/desktop/src/bot_cmds.rs` 26311 B，LF 691 / CR 0（工作区纯 LF，未改动）；
- `REVIEW.md` 346690 B，LF 1693 / CR 0（纯 LF）。

只读重跑 `cargo test --manifest-path rust/Cargo.toml -p musedesk-desktop --offline`：`running 4 tests`，4 passed / 0 failed / finished in 0.16s（`stale_reply_guard_rejects_an_old_bubble_when_the_baseline_was_blinded`、`stale_reply_guard_matches_bubbles_ignoring_whitespace_and_keeps_the_baseline_check`、`running_guard_refuses_a_second_step_for_the_same_project`、`account_turn_lock_serialises_one_account_and_keeps_others_parallel`）。

### 已核对（PASS）

| 项 | 事实 | 结论 |
|---|---|---|
| 快照时机 | `bot_cmds.rs:364-366`：`baseline = last_reply(&win)` → `before_bubbles = assistant_bubble_keys(&win)` → 再 `inject_message(&win, &prompt, true)`；两次 eval 都在 `open_new_side_chat` + `wait_for_composer` 之后、发送之前 | 与文档「在 `inject_message` 之前取快照」一致 |
| 陈旧判定 / 轮询语义 | `reply_is_stale`（`:304-310`）：`current.is_empty() || current == baseline` 直接 true；否则 `reply_key(current)` 非空且命中 `before_bubbles` 任一条 → true。循环（`:373-390`）只在 stale 时 `stable = 0`（不动 `candidate`）；非 stale 保持原 `current == candidate` 计数 / 新候选重置；超时仍返回非空 `candidate`、空则 `Err(等待回复超时)` —— 比旧实现只多「发送前气泡命中即拒」 | 不改超时 / 候选保留语义 |
| `before_bubbles` 覆盖 | `ASSISTANT_BUBBLES_SCRIPT`（`:282-294`）遍历全部 `[class*="hatch-agent-bubble-bg"]`（不筛可见性 / 尺寸 / 过滤词），跳过 `BUTTON` 与含 `textarea, input` 的容器，同时收 `innerText` 与 `textContent` 的去空白 key（非空且二者不同才重复 push）；其超集覆盖 `extract_last_reply_script`（`theater_scripts.rs:273-296`）可见性 + Tier1 同选择器路径取到的气泡 | 可见 / 隐藏旧气泡都能进快照 |
| 失败退化 / Token 处理 | `assistant_bubble_keys`（`:319-327`）只在 `Ok(Value::Array)` 时 `filter_map(as_str)`，其余（JS 抛错走 `eval_value` 的 `ok:false` → `Err`、超时、非数组）一律 `Vec::new()`，不阻塞发送；脚本内 `(s || '').replace(/\s+/g, '')` 对 `innerText`/`textContent` 缺失（如 SVG 元素）安全 | 与文档「失败退化为空表，不阻塞发送」一致 |
| JS 脚本语法 / 求值包装 | `ASSISTANT_BUBBLES_SCRIPT` 是 `r##"..."##` 原文，无 `"#` 冲突；`eval_value`（`theater_cmds.rs:35-78`）包成 `JSON.stringify({ok:true, value:(script)})`，IIFE 返回 `string[]` 可序列化；脚本里 `for (const el of ...)` / 箭头函数 / `const` 在 WebView2（Chromium 154）可用 | 无异常 / 序列化风险 |
| 单测 | 2 条新测试（`:664-690`）与文档描述一致：第 1 条断言 baseline 空时旧气泡 `reply_is_stale(old,"",&[key(old)])` 为 true、空 current 为 true、`PONG-P89` 为 false；第 2 条断言换行/空格差异命中、`current == baseline` 仍拒、含旧气泡的新文本（`PONG-B89\n\nARTIFACT…`）不被拒、普通新回复不被拒。实测 4 passed | 测试通过（措辞小问题见发现 5） |
| 留档 / 盘面 | `verify-shell/run21.out` 5 行、500 B：`prep`=mock-A `acct-1a287a8460d-0` / mock-bot-A、`proj-1a289efe497-0` 5013 ms、`final` 3 dispatches / 10 events / in·bot·out `done` attempt 1 / `["out-1.md","bot-1.md"]`、`ASSERTIONS all passed` / `EXIT 0`；盘面同项目 `state.json` completed / status unknown（mock echo）/ artifacts 各 124 B 与 `run21.out` 一致。`run20.muse-A.out` / `run20.muse-B.out` 各 8 行、2160 B：A3 `proj-1a289f06981-3` 7612 ms、B2 `proj-1a289f0c9ce-5` 7627 ms，`contract: {"bot":["done",1,"","done"],"out":["done",1,"",""]}`、`bot-1.md`=`PONG-*\\n\\nARTIFACT\\nstatus: DONE\\nfiles: -`、`out-1.md`=`PONG-*`，与盘面 40 B / 8 B 产物及 `state.json`（`output.status="done"`、`diff=null`、`files=[]`）逐字一致 | 一致 |
| 五跑真站项目 | `proj-1a289f0183d-1`（6.58 s 档，dir mtime 00:15:49）、`proj-1a289f038db-2`（00:16:01）、`proj-1a289f06981-3`（00:16:11）、`proj-1a289f09f39-4`（00:16:26）、`proj-1a289f0c9ce-5`（00:16:35）均在盘：completed / dispatches 3 / maxDispatches 12 / in·bot·out done attempt 1 / 10 条事件同序 / bot `output.status="done"` / 40 B + 8 B 产物；`project.json` 的 `createdAt` 间隔（A1→A2 8.35 s、A2→A3 12.45 s、A3→B1、B1→B2 10.90 s）与表列 elapsed（6581 / 10690 / 7612 / 9137 / 7627 ms）+ 轮询开销相容 | 一致（仅 A3/B2 有 stdout 留档，见发现 6） |
| 上一轮留档 | `verify-shell/run20.muse-A.flake.json`（1035 B，35 行）两跑：`proj-1a2894b9521-0` 7627 ms、`proj-1a2895336c2-0` 8117 ms，bot `status unknown`、out = 旧气泡「好，记下了：zmin20133…」，与盘面两项目 `state.json`/`cache.json` 一致；`probeA_after_flake.json`（987 B，17 行）`bcount:5`、`hasPong:true`、texts[4]=`PONG-P89 ARTIFACT status: DONE files: -`、`switcher:true`、`compose:false`、`chatsInPanel:3`，与文档引用一致 | 一致 |
| 运行态 / 构建顺序 | `rust/apps/desktop/src/bot_cmds.rs` mtime 00:13:21，`rust/target/debug/musedesk-desktop.exe` mtime 00:15:06（晚于源码），`DevToolsActivePort` 首行 `57202`、`/json/version` 返回 `Edg/154.0.4258.62`，`tasklist` 有 `musedesk-desktop.exe` PID 39624；run21 项目 00:15:34 → A1 00:15:43 → A2 00:15:50 → A3 00:16:03 → B1 00:16:17 → B2 00:16:28 顺序与留档 mtime（run21.out 00:15、run20.*.out 00:16）一致 | 与「第 8 次构建 / 主窗 57202」一致 |
| 文档口径 | 第十三轮 / 第十四轮 / 缺口第一条与 `rust/README.md` Twelfth–Fourteenth / `Next` 已按「`parse_diff` 真站丢围栏 → `output.diff=None`」与「守卫按文本比、重复旧文本会等到 240s 超时」写明未修（`VERIFICATION.md:1398`、`:1402`；`rust/README.md:833-835`、`:848-852`、`:855-858`）；根因仍写「推断（未证实）」/「Inferred (not proven)」，未升级为「已证实」 | 缺口口径一致（局部矛盾见发现 1/4/5/6） |

### 非阻断发现

1. **（中，「重启后页面仍带上一轮旧气泡」是未留档推断，且与守卫文本限制及 A1 6.58 s 结果相抵）** — `VERIFICATION.md:1396` 写「重启后首跑（A1）也没再出现旧气泡假回复（重启后页面仍带上一轮旧气泡，正是上次的触发条件）」；`rust/README.md:829-830` 写「the first run after restart (A1) had no stale reply even though the page still carried the previous session's bubbles」。盘面没有任何 A1 发送前的 DOM 探针留档（`verify-shell/` 最新探针输出仍是 21:24 的 `probeA_after_flake.json`；`probe_trigger.mjs` 00:05 / `probe_prompttext.mjs` 00:06 没有对应输出文件），A1 只有终端回显与 `proj-1a289f0183d-1` 盘面（completed / `output.status=done` / 40 B 产物）。更关键的是逻辑张力：上一轮 muse-A 页面最后的旧气泡正是 `PONG-P89 ARTIFACT status: DONE files: -`（`probeA_after_flake.json` texts[4]），与 A1 的回复 `bot-1.md`（40 B，`PONG-P89\\n\\nARTIFACT\\nstatus: DONE\\nfiles: -`）去空白后**逐字相同**；若该旧气泡真在 A1 的 `before_bubbles` 里，`reply_is_stale`（`bot_cmds.rs:304-310`）会按文档自己写的已知限制 ② 把它拒到 `REPLY_TIMEOUT_MS`（240 s）超时，而 A1 实际 6.58 s 就 `done`（与项目 `createdAt` 时间线相容）。因此 A1 成功只能证明「本次没有返回旧气泡 / 判陈旧」，不能证明「页面上确实带着上一轮同名旧气泡时仍判对了」；括号里那句要么是推断，要么当时旧气泡并不在快照里（也说明守卫在真实重放场景下是否真被触发未证实）。**建议**：把该句改成推断措辞（「A1 首跑未出现假回复；重启后当时是否仍带着上一轮同名旧气泡未留档探针，未证实」），或补一次重启后发送前的 `before_bubbles` 探针留档；同时不要把 A1 当作「重启触发条件已覆盖」的证明。

2. **（低，`before_bubbles` 不按 `REPLY_MAX_CHARS` 截断 → 超长旧气泡在 baseline 被致盲时仍漏拒）** — `extract_last_reply_script(REPLY_MAX_CHARS)`（`bot_cmds.rs:272`、`:313`）在 `theater_scripts.rs:270-271` 把超长回复截成前 32,000 字符 + `…`；而 `ASSISTANT_BUBBLES_SCRIPT`（`:282-294`）收集完整 `innerText`/`textContent` key、无截断，`reply_is_stale`（`:308-309`）又是整串相等比较。若某个旧气泡去空白后超过 32,000 字符且 `baseline` 为空（正是守卫要防的旁聊面板致盲路径），extractor 返回的 current 是截断串 + `…`，永远不等于 `before_bubbles` 里的完整 key → 旧长气泡仍会被连续两次稳定后当新回复接受。同时每次轮询/快照都会把超长气泡整段经 JSON 传回 Rust。**建议**：快照侧同样截到 `REPLY_MAX_CHARS`（或 `reply_is_stale` 以 `before_bubbles` key 的前缀 + 截断规则比较，例如对 `key.ends_with('…') && key[..]` 做前缀匹配，或对 current 与 before key 都按 `take(REPLY_MAX_CHARS)` 截断后比较），并补一条超长气泡单测。

3. **（极低，`reply_key` 与 JS `\\s` 的空白集合不完全一致）** — JS 快照用 `replace(/\\s+/g, '')`（`bot_cmds.rs:283`），Rust `reply_key` 用 `char::is_whitespace()`（`:296-298`）。两者差两个码位：Rust 视 U+0085（NEL）为空白、JS `\\s` 不剥；JS `\\s` 剥 U+FEFF（BOM）、Rust `is_whitespace` 不剥。两侧定义不完全对齐（文档说「`reply_key` 把 `innerText` 的换行与快照 key 对齐」——对常规换行/NBSP/全角空格成立，对这两个码位会令旧气泡 key 与 current key 不等 → 漏拒）。实际回复几乎不会出现这两个字符，故极低。**建议**：只用 ASCII 空白集合（如 `c.is_ascii_whitespace()` 与 `/[\\t\\n\\r ]+/g`）或两边都按同一 Unicode 集合剥除。

4. **（极低，第十二轮段同一行留档轮次自相矛盾）** — `VERIFICATION.md:1336` 行首括注已改成「`run20.*.out` 每次复跑覆盖，当前留档为第十四轮第 8 次构建的绿跑」，同段句末仍写「（先清空，每行即时 append；第十二轮为 7 行，第十三轮驱动加 `contract:` 行后 8 行，当前留档是第十三轮复跑）」。同句两说，读者无法判断现留档轮次。**建议**：句末改为「…当前留档为第十四轮复跑（第 8 次构建，见第十四轮）」。

5. **（极低，测试描述「含旧气泡前缀」不实）** — `VERIFICATION.md:1382` 写第二条单测「含旧气泡前缀的新回复不被误拒」；实际 `bot_cmds.rs:678-688` 的 before key 是 `ARTIFACTstatus:DONEfiles:-`，新回复 `PONG-B89\\n\\nARTIFACT\\nstatus: DONE\\nfiles: -` 是把旧气泡放在**后缀**，且判定是 `reply_key(current)` 整串与旧 key 相等、不是前缀/startsWith 规则；测试并未验证「旧气泡为前缀 / 包含旧气泡」的语义，只验证了整串相等不误伤含旧文本的新文本。**建议**：改成「包含旧气泡文本的新回复（整串不等）不被误拒」。

6. **（极低，构建时长表述算术矛盾 + 第 7 次构建 / A1·A2·B1 无留档）** — `VERIFICATION.md:1396` 写「构建：第 7 次 1m06s、第 8 次 30.07s（含 `cargo test -p musedesk-desktop` 的 test 编译 1m07s）」：30.07 s 不可能包含 1m07s；盘面 `bot_cmds.rs` mtime 00:13:21 → `musedesk-desktop.exe` mtime 00:15:06（约 105 s）与「`cargo test` test 编译 ~1m07s + `cargo build` 30.07s」两次命令相符，故 30.07 s 只是 build 本身。另「第 7 次构建先跑过一轮同样全绿」（`VERIFICATION.md:1384`、`rust/README.md:822-823`）与 A1/A2/B1 的 `elapsedMs`/stdout 均无留档（`run21.out`/`run20.*.out` 已被第 8 次构建覆盖；A1/A2/B1 仅盘面项目可佐证完成，elapsed 数字只见于文档/终端回显）。**建议**：改「第 8 次 `cargo build` 30.07s；另 `cargo test` test 编译 1m07s」，并对第 7 次构建 + 未留档三跑的 elapsed 注明来源（终端回显 / 盘面时间线，未留档）。

### 未改 / 状态

`REVIEW.md` 仅第一行 `reviewed-by` 注释改为 rev27 + 本 § 追加（python 二进制读写、纯 LF、写后复核 CR = 0）；未改 `VERIFICATION.md` / `rust/README.md` / `bot_cmds.rs` / 测试 / 仓外脚本 / 盘面，未 commit、未 stash、未 kill 或重启壳（PID 39624）、未跑任何 driver / 探针；仅只读跑了 `cargo test -p musedesk-desktop --offline`。写后 `git status --short`：

```
 M REVIEW.md
 M VERIFICATION.md
 M rust/README.md
 M rust/apps/desktop/src/bot_cmds.rs
```

### 主线程处理（rev27 之后，commit 前）

6 条（1 中 / 1 低 / 4 极低）逐条处理；第 2、3 条改了实现并重编第 9 次构建、在 mock 与真站重跑，其余为文档修正：

- **1（中，A1「页面仍带上一轮旧气泡」无留档且与文本守卫 + 6.58s 相抵）— 已改文档 + 补探针留档**：两文档删掉该推断；`VERIFICATION.md` 第十四轮与 `rust/README.md` Fourteenth pass 改写为：重启后首跑 A1 未再假回复；A1 之前探过一次静止页并留档 `verify-shell/probeB_preA1.json`（激活 muse-A 后 2.5s：`https://muse.ai/` 落地页、`bubbles:0`、`textareas:0`），发送前快照时刻的 DOM 无探针；A1 在 9.1s 内拿到 `PONG-P89` 只说明其 `before_bubbles` 不含与本次回复同文本的条目（若含则按文本相等拒到 240s）。不再把 A1 当「重启仍带旧气泡」的证明。
- **2（低，`before_bubbles` 未截断 → >32k 旧气泡在 baseline 致盲时漏拒）— 已改代码 + 测试**：`bot_cmds.rs` 把常量改成 `ASSISTANT_BUBBLES_TEMPLATE` + `assistant_bubbles_script(REPLY_MAX_CHARS)`，脚本对每个 `innerText` / `textContent` 先 `trim()`，再与 extractor 一样 `t.slice(0, MAX_LEN) + '…'` 后才去空白——超长旧气泡快照 key 与 extractor 返回的截断文本一致。新增 `stale_reply_guard_mirrors_the_extractor_clip_and_whitespace_class`（`"A"×32000 + "…"` 同 key；脚本含 `MAX_LEN = 32000`、`t.slice(0, MAX_LEN) + '…'`）。
- **3（极低，Rust `is_whitespace` 与 JS `\s` 集合不一致）— 已改代码 + 测试**：JS 侧改用显式 Unicode `White_Space` 字符类 `[\t\n\v\f\r \u0085\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]`（含 U+0085、不含 U+FEFF），与 Rust `char::is_whitespace` 同集合；测试断言脚本含 `\u0085`。
- **4（极低，第十二轮行内留档轮次矛盾）— 已改文档**：`VERIFICATION.md:1336` 行首与句末统一为第十四轮第 9 次构建。
- **5（极低，「含旧气泡前缀」不实）— 已改文档**：第十四轮测试描述改为「以旧气泡为后半段的新回复不被误拒」。
- **6（极低，构建时长算术 + 第 7 次构建 / A1·A2·B1 无留档）— 已改文档**：构建时长拆为独立命令（第 7 次 1m06s；第 8 次 `cargo build` 30.07s + `cargo test` 1m07s；第 9 次 `cargo test` 46.53s + `cargo build` 25.31s）；注明 A1/A2/B1 与第 7/8 次构建那轮只有当次 stdout 未留档、以盘面与当次输出为据；留档 `run20.muse-A.out` / `run20.muse-B.out` 现为第 9 次构建的 A3 / B2。

**rev27 修复后的复验（第 9 次构建）**：`cargo test -p musedesk-desktop --offline` 5 passed（2 旧 + 3 新，46.53s）；`cargo build -p musedesk-desktop --offline` 25.31s；kill 旧壳后重启（主窗 CDP 62938，PID 39092）；`run21_mock_smoke.mjs 62938` → `proj-1a289f9cd75-0` 4976 ms 绿（`run21.out` 5 行）；真站 `run20_real_bot_chat.mjs 62938` 五跑：muse-A `proj-1a289fa3155-1` 9107 ms / `proj-1a289fa5c35-2` 7599 ms / `proj-1a289fa80be-3` 7589 ms，muse-B `proj-1a289fabe4d-4` 10695 ms / `proj-1a289faeef5-5` 7607 ms，全部 `ASSERTIONS all passed` / `EXIT 0`、`contract ["done",1,"","done"]`、`bot-1.md` = `PONG-*` + `ARTIFACT\nstatus: DONE\nfiles: -`、`out-1.md` = `PONG-*`；留档 `run20.muse-A.out`（A3）/ `run20.muse-B.out`（B2）各 8 行。两文档仍纯 CRLF（`VERIFICATION.md` 181173 B LF/CR/CRLF 1432；`rust/README.md` 77360 B 911）；本文件纯 LF（CR=0）。未 commit。


## § rev28 — P8.13 真站 `parse_diff` 围栏还原（withFences）复审

**结论：PASS with non-blocking findings**（0 阻断：`gen_theater_scripts.py` 重跑与工作区 `theater_scripts.rs` sha256 一致、`p2_parity` 23 passed / `graph_flow` 35 passed、`extract_fences_smoke.mjs` 实跑 headless Edge CDP 6 passed / 0 failed、`run21.out`/`run20.muse-A.out`/`run20.muse-B.out` 与盘面 5 个项目及 A/B3 `state.json` `runs.bot.output.diff` 非空逐项对上、`VERIFICATION.md`/`rust/README.md` 纯 CRLF、`REVIEW.md` 纯 LF。5 条非阻断：`withFences` 用 `text.indexOf(needle)` 且不跳过已替换文本，正文同文/重复 `<pre>` 会替换错处并嵌套围栏（中）、流式半截 body 总被补成闭合围栏而 `parse_diff` 接受任意非空内容，可产出非空截断 diff（中）、语言标签选择器被祖先分支遮蔽且 header 多文字会污染语言（低）、B1/B2 成因与 13230/9130 ms 无探针/留档却写成事实（低）、`needle.trim()` 吃首行缩进导致标签行判断失效（极低））

### 范围

HEAD `447745c`（P8.12）。复审前 `git status --short`：

```
 M VERIFICATION.md
 M electron/theater.ts
 M rust/README.md
 M rust/crates/musedesk-runtime/src/theater_scripts.rs
 M rust/crates/musedesk-runtime/tests/p2_parity.rs
?? rust/scripts/extract_fences_smoke.mjs
```

`git diff --numstat`：`29/3 VERIFICATION.md`、`51/4 electron/theater.ts`、`40/5 rust/README.md`、`51/4 theater_scripts.rs`、`9/0 p2_parity.rs`。`git diff --check` 无输出（exit 0；两条 LF→CRLF 提示属 `core.autocrlf=true` 正常提示）。只读重跑了 `python rust/scripts/gen_theater_scripts.py`：生成内容与工作区字节完全一致（sha256 前后均 `de383873e30c06cf824b9f7cbcb8c91d508b30072d8c519214a48ca509139f7e`，25960 B），仅 `theater_scripts.rs` mtime 被重写为 00:52:15，`git diff` 无变化。另用 /tmp 独立探针在 headless Edge 里直接 eval 从 `theater_scripts.rs` 抽出的模板验证边界（未改仓库文件）。

行尾 / 字节（python 二进制计数）：
- `VERIFICATION.md` 186766 B，LF 1458 / CR 1458 / CRLF 1458（纯 CRLF）；
- `rust/README.md` 80544 B，LF 946 / CR 946 / CRLF 946（纯 CRLF）；
- `electron/theater.ts` 38045 B，LF 963 / CR 963 / CRLF 963（纯 CRLF，未破坏原行尾）；
- `rust/crates/musedesk-runtime/src/theater_scripts.rs` 25960 B，LF 634 / CR 0（与 HEAD 同为 LF）；
- `rust/crates/musedesk-runtime/tests/p2_parity.rs` 22002 B，LF 536 / CR 0（与 HEAD 同为 LF）；
- `rust/scripts/extract_fences_smoke.mjs` 9904 B，LF 229 / CR 0（新文件，LF）；
- `REVIEW.md` 写前 364952 B，LF 1772 / CR 0（纯 LF）。

### 已核对（PASS）

| 项 | 事实 | 结论 |
|---|---|---|
| 实现接线 | `electron/theater.ts:94` 起把 `el` 放进 `tier1` / `candidates`；`:103`、`:105`、`:218` 三处 return 均 `formatOut(withFences(el, text))`（2×Tier1 + 1×Tier2）；`p2_parity.rs:60-67` 断言模板含 `withFences`、`data-hatch-code-block`、`.hatch-md-code-header span`、`language-`、`diffLike`、fence 拼接、终点表达式，并数 `withFences(` = 3 | 与文档描述一致 |
| 生成一致性 | 重跑 `gen_theater_scripts.py` sha256 不变；`theater_scripts.rs:273-317` 的 `withFences` 与 `theater.ts:38-81` 逐行一致（`__MAX_LEN__` 占位）；`theater_scripts.rs:339/341/454` 三处调用 | 一致（仅 mtime 变更） |
| 模板行为（合成） | 我独立跑 `node rust/scripts/extract_fences_smoke.mjs` → `PASS` 6 条、`6 passed, 0 failed, 6 total`、exit 0；脚本确实从 `theater_scripts.rs` 正则抽 `EXTRACT_LAST_REPLY_TEMPLATE`、替换 `__MAX_LEN__→32000`、经 CDP `Runtime.evaluate` 在真实 headless Edge/Chrome 页面跑 5 个 fixture 并断言整串（含 innerText 双换行、裸气泡不变、无 header diff 推断、python 语言保留、`language-diff` class 回退） | 非空跑，断言可信 |
| 单测 | `cargo test -p musedesk-runtime --test p2_parity --offline` → `23 passed; 0 failed`；`cargo test -p musedesk-core --test graph_flow --offline` → `35 passed; 0 failed` | 与文档数字一致 |
| 真壳运行态 | 当前 `musedesk-desktop.exe` PID `33888` 存活，`curl http://127.0.0.1:59807/json/version` 返回 `Edg/154.0.4258.62`，主窗 CDP `59807` 与文档一致；exe mtime `00:46:50` 晚于 `theater.ts` `00:43:08`、`bot_cmds.rs` `00:24:26`、`p2_parity.rs` `00:45:14` | 与「第 10 次构建 / 主窗 59807」一致（构建次数与 1m01s 本身无日志可查） |
| 留档行数/内容 | `verify-shell/run20.muse-A.out` 8 行 2472 B（mtime 00:47:49）、`run20.muse-B.out` 8 行 2480 B（00:49:39）、`run21.out` 5 行 500 B（00:49:54），末尾均有换行；`run21.out` `proj-1a28a0f5051-4` 4969 ms / `ASSERTIONS all passed` / `EXIT 0`，与 `state.json`（mock echo `status=unknown`、bot 124 B）一致 | 一致 |
| 真站证据 | `proj-1a28a0d5ff2-0`（A，7609 ms）`state.json` `runs.bot.output.diff` = `--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-old\n+new`、`status=done`、`bot-1.md` 123 B 含 ```diff、`out-1.md` 33 B 仅正文；`proj-1a28a0f051a-3`（B3，9172 ms）同样 `diff` 非空、`files=["a.txt"]`、`bot-1.md` 127 B 含 `files: a.txt` + ```diff、`out-1.md` 33 B；`proj-1a28a0dbbcd-1`（B1）`raw`=`PONG-B89…`、`diff=null`、`status=done`；`proj-1a28a0e1da4-2`（B2）`raw` 末尾为 `files: a.txt\ndiff`、`files=["a.txt"]`、`diff=null`、`status=done`；项目目录 mtime 顺序 00:47:49 → 00:48:18 → 00:48:39 → 00:49:38 → 00:49:54 与 A/B1/B2/B3/run21 次序相容 | 与文档表一致（13230/9130 ms 见发现 4） |
| 根因证据 | `verify-shell/probe_pre_dom.json`（thread 7460a251）：`pre.innerHTML` 里 `.chl-line` 每行含 `\n`，`CODE` `textContent` 为单换行、`pre.innerText`/`lastText` 为双换行且 header `<span>diff</span>` 独立成行，与文档「`code.textContent` 单换行、`innerText` 丢围栏并加空行」一致；`probe_codeblock.json` 的 `codeText` 是 `c.innerText`（脚本 `:19`）不是 `textContent`，与 `probe_pre_dom` 不矛盾 | 一致 |
| 文档口径 | `VERIFICATION.md:1400-1424` / `rust/README.md:845-868` 新增 Fifteenth pass；line 1334/1359 更新留档覆盖轮次；缺口列表 `VERIFICATION.md:1428` 与 README `Next` `:877-902` 把 `output.diff` 非空记为已修、流式/晚渲染列为未修；`parse_diff` 未改，本轮确实只在抽取脚本重建围栏 | 数字与盘面对上（未证实推断见发现 4） |

### 非阻断发现

1. **（中，`withFences` 的 `text.indexOf(needle)` 不跳过已替换区域：正文同文 / 重复 `<pre>` 会替换错位并嵌套围栏）** — `theater.ts:65-78`（生成 `theater_scripts.rs:301-314`）对每个 `<pre>` 都 `origAt = text.indexOf(needle)`，且 `text` 在前一次替换后已被改写。两种情况实测（headless Edge 直接 eval 生成模板）：
   - 正文先出现与代码块同文的文本：气泡 `call print(1) first` + `<pre>print(1)</pre>` → `call ```\nprint(1)\n``` first\nprint(1)`（行内 `print(1)` 被换成围栏，真正的 `<pre>` 原样留下）；
   - 两个相同单行 `<pre>`（`innerText` 等于单行 body，无双换行差异）：`A<pre>print(1)</pre>B<pre>print(1)</pre>C` → `A\n```\n```\nprint(1)\n```\n```\n\nB\nprint(1)\n\nC`——第二次迭代命中第一个刚插入的 fence body，第一块被嵌套破坏、第二块从未加围栏。
   影响：模型回复里先文字提到代码或在正文引用 diff 行，或回复含两个相同/重叠代码块时，重写会改错位置、产生坏围栏，`parse_diff` 仍可能 `None` 或把正文行错当 diff；当前真站两跑是单块且正文无同文，未暴露。**建议**：按 `<pre>` 在 `innerText` 中的顺序维护搜索游标（或按 `el` 里 pre 前后文本定位），已插入 `fenced` 之后继续搜索并校验匹配不在已替换区间；补「正文含同文 / 两个相同单行 `<pre>`」两条 smoke fixture。

2. **（中，流式半截 body 也会被补闭合围栏，`parse_diff` 会收下非空截断 diff）** — `theater_scripts.rs:281-314`（`theater.ts:45-78`）只要 `body.trim()` 非空就把 `fenced = ```lang\nbody\n``` ` 写回；`musedesk-core/src/contract.rs:134-152` 的 `parse_diff` 只要 ```diff 围栏内 `buf.trim_end()` 非空就返回 `Some`。因此流式输出在 `diff` 代码块**已进入部分行**时停顿满稳定窗口（`REPLY_POLL_MS=1500` × `REPLY_STABLE_POLLS=2`，`bot_cmds.rs:266-268`、`:385-402`，首次读到收下约 3.0 s 不变），抽取器会把未流完的 body 自动闭合，`parse_diff` 产出**非空截断 diff** 而非 `None`。文档只写了 B2 的 header-only 情形（`raw` 末尾 `diff`，`diff=None`），`VERIFICATION.md:1424` / README `:891-902` 还把「the fence itself」视为已闭合问题。影响：真站流式 diff 停顿时可能把半截补丁静默落盘为 `output.diff`，比 `None` 更难发现（页面 prose 上有 `data-hatch-markdown-streaming` 属性可作可用判据，但当前脚本不看）。**建议**：body 只在代码块/回复已稳定或 `data-hatch-markdown-streaming="false"` 时加围栏（或流式期只还原围栏不改写端点/不闭合），并对「部分 body」补 smoke + `parse_diff` 单测说明预期（None 或拒绝不完整 hunk）。

3. **（低，语言标签选择器被祖先分支遮蔽；header 有额外文字会污染 lang）** — `theater_scripts.rs:286`（`theater.ts:50`）`block.querySelector('.hatch-md-code-header span, .hatch-md-code-header')` 是选择器列表，`querySelector` 按树序返回第一个匹配节点：`.hatch-md-code-header` 容器先于其子 `span` 出现，实测返回 `DIV.hatch-md-code-header`，`span` 分支实际永远走不到；`p2_parity.rs:62` 只断言模板含 `.hatch-md-code-header span` 子串，掩盖了这一点。当前 live DOM 的 header `textContent` 恰只有 `diff`（复制按钮只有 `aria-label`）所以输出正确；若 header 含可见文字（如 `<span>diff</span><span>Copy</span>`），`split(/\s+/)[0]` 得 `diffCopy`，清洗小写后变 `diffcopy`，围栏 ```diffcopy → `parse_diff` 只认 ```diff 会丢 diff（实测 fixture 输出 ` ```diffcopy `）。此外 `lang.replace(/[^A-Za-z0-9_+#.-]/g,'')` 会静默吞掉中文/符号，可能把「diff复制」拼成 `diff` 以外的串。**建议**：改为 `.hatch-md-code-header > span` 或显式排除 `.hatch-md-code-actions` / 取 header 的直接子 span 且校验 token 属 `[A-Za-z0-9_+#.-]+`；补一条 header 带额外文字的 fixture。

4. **（低，B1/B2 成因是推断却写成事实，且 B1/B2 精确耗时无留档）** — `VERIFICATION.md:1424` 写「B1 中 muse-B 换号后首次发送，页面还没渲染出旧气泡，`before_bubbles` / `baseline` 为空 → 旧气泡在发送后才出现并被当成新回复」「B2 中模型流式输出代码块时 header `diff` 已出现而 body 未流完」，`:1428` 与 `rust/README.md:865-868`、`:891-898` 重复为既成事实。盘面能证明的只有：B1/B2 最终 `output.status=done`、`raw` 分别是 `PONG-B89…` 与末尾 `files: a.txt\ndiff`、`diff=None`（且 B1 未等 240s 超时，说明确实没命中 `reply_is_stale`）；没有 B1 发送前 `before_bubbles` 探针，也没有 B2 流式逐帧留档（`probe_stream*.jsonl` 是 00:34–00:37 的旧线程 T89 / 7460a251，不是 B1/B2；`probe_codeblock.json` 是 B3/A 类带 body 的块）。表里 B1 `13230 ms` / B2 `9130 ms` 在 `verify-shell/` 和 `/tmp` 都找不到对应 stdout（文档已写「B1/B2 当次 stdout 未存」，但数字本身只剩文档/终端回显）；`:1417`「最初版本…冒烟首跑得 `…+new\n```\n+new`」同样无留档。**建议**：B1/B2 因果改成「推断（未证实）」（与前轮 flake 口径一致），或补 B1 发送前快照 / B2 流式抓帧；`13230/9130 ms` 注明来自当次终端回显未留档。

5. **（极低，`needle.trim()` 会吃掉首行缩进，导致标签行回退判断失效）** — `theater_scripts.rs:301` `(pre.innerText || '').replace(/\n+$/,'').trim()` 会用 `trim()` 去掉首行缩进（如 diff/代码第一行带空格或 tab），随后 `origAt = text.indexOf(needle)` 落在缩进之后；`:306-307` 因 `before` 以空格而非 `\n` 结尾，`before.endsWith('\n')` 为假，header 语言标签行不会被前移吞掉，结果文本留下 `diff` 标签行且围栏前带缩进（`diff\n  ```diff`）。`parse_diff` 用 `trim_start()` 仍能识别，影响是残留标签行/缩进与文档「header label 行被替换」不完全一致。**建议**：只去尾部换行、不动首行缩进（或定位时把首行缩进纳入 needle/替换区间），fixture 补首行缩进的代码块。

### 未改 / 状态

`REVIEW.md` 仅第一行 `reviewed-by` 注释改为 rev28 + 本 § 追加（python 二进制读取→decode→处理→encode 写回、纯 LF、写后复核 CR = 0）；未改 `VERIFICATION.md` / `rust/README.md` / `electron/theater.ts` / `theater_scripts.rs` / `p2_parity.rs` / 新 smoke 脚本 / 盘面，未 commit、未 stash、未 kill 或重启壳（PID 33888 保持运行）、未跑 run20/run21 driver。仅重跑 `gen_theater_scripts.py`（输出与工作区字节相同，sha256 未变，仅 mtime 被刷新）、`node rust/scripts/extract_fences_smoke.mjs`（headless 浏览器，6/6）、`cargo test -p musedesk-runtime --test p2_parity --offline`（23 passed）、`cargo test -p musedesk-core --test graph_flow --offline`（35 passed），以及 /tmp 下的只读 headless 探针（不落仓）。写后 `git status --short`：

```
 M REVIEW.md
 M VERIFICATION.md
 M electron/theater.ts
 M rust/README.md
 M rust/crates/musedesk-runtime/src/theater_scripts.rs
 M rust/crates/musedesk-runtime/tests/p2_parity.rs
?? rust/scripts/extract_fences_smoke.mjs
```


### 主线程处理（rev28 之后，commit 前）

5 条（2 中 / 2 低 / 1 极低）逐条处理；1、3、5 改了实现 + 新增 5 条 headless fixture，2 改为流式门（不改 `parse_diff`），4 改文档措辞；重编第 11 次构建并在 mock 与真站两号复跑：

- **1（中，`withFences` 用 `indexOf(needle)` 不跳已替换区域 → 正文同文/重复 `<pre>` 替换错位并嵌套）— 已改实现 + 2 条 fixture**：`withFences` 改为维护搜索游标 `cursor` 与 `findAt(ndl)`：从 `cursor` 起找 `text.indexOf(ndl, from)`，要求匹配前是字符串起点或 `\n`、匹配后是终点或 `\n`，命中后 `cursor = at + fenced.length`；后续 `<pre>` 不会命中刚插入的围栏。新增 `same_text_in_prose_does_not_hijack`（`call print(1) first` + `<pre>print(1)</pre>` → 只换 `<pre>`）与 `two_identical_pres_are_fenced_once_each`（两个相同单行 `<pre>` 各成一块、`\``\``\`` 计数 4、无 `\``\``\``\``）。
- **2（中，流式半截 body 被自动闭合，`parse_diff` 收下非空截断 diff）— 已加流式门 + 1 条 fixture；「截断回复被当稳定」仍未修**：`withFences` 开头检查 `el.getAttribute('aria-busy') === 'true'` / `el.closest('[aria-busy="true"]')` / `el.querySelector('[data-hatch-markdown-streaming="true"]')`，任一成立直接返回原文（不闭合、不改写）；实测 live DOM `.prose` 带 `data-hatch-markdown-streaming="false"`、气泡容器 `aria-busy="false"`（`/tmp/probe_stream_attrs.mjs`）。新增 `streaming_reply_is_left_unfenced`（`RENDERED` 的 `.prose` 注入 `data-hatch-markdown-streaming="true"` → 输出不含围栏仍含 `--- a/a.txt`）。`parse_diff` 未改；文档已写明流式门只防「截断非空 diff」，回复在两拍稳定后被提前收下仍是缺口。
- **3（低，header 选择器被祖先遮蔽、header 多文字污染 lang）— 已改实现 + 1 条 fixture**：改为 `block.querySelector('.hatch-md-code-header')` 后遍历 `head.children`，跳过 `BUTTON`，取第一个有文本的直接子 `SPAN`，无则退回 `head.textContent`；`p2_parity` 断言改查 `block.querySelector('.hatch-md-code-header')` 与 `ch.tagName === 'SPAN'`。新增 `header_extra_span_keeps_language_clean`（`<span>diff</span><span>Copy</span>` → `` ```diff ``、不含 `diffcopy`）。
- **4（低，B1/B2 因果写成事实 + 13230/9130 ms 无留档）— 已改文档**：`VERIFICATION.md` 第十五轮 B1/B2 因果改为「推断（未证实）」并注明无 `before_bubbles` 探针、无流式逐帧留档；墙钟与首跑数字注明来自当次终端回显未留档；`rust/README.md` 同步改为 `inferred`；缺口段同步标注「（推断，B1/B2）」。
- **5（极低，`needle.trim()` 吃首行缩进）— 已改实现 + 1 条 fixture**：`rawNeedle = (pre.innerText || '').replace(/\n+$/, '')` 不 trim，`findAt(rawNeedle)` 失败才退回 `rawNeedle.trim()`；新增 `indented_first_line_keeps_spaces`（首行 `  print(1)` 保留、header 标签行仍被吞）。

**rev28 修复后的复验（第 11 次构建）**：`node rust/scripts/extract_fences_smoke.mjs` → **11 passed, 0 failed**（原 6 + 新 5）；`cargo test -p musedesk-runtime --test p2_parity --offline` 23 passed、`cargo test -p musedesk-core --test graph_flow --offline` 35 passed；`gen_theater_scripts.py` 重生成 `theater_scripts.rs` 27308 B（LF 674）。`cargo build -p musedesk-desktop --offline` 1m00s（kill 第 10 次 PID 33888 后），清 `DevToolsActivePort` 重启，PID 5808，主窗 CDP 52417。`run21_mock_smoke.mjs 52417` → `proj-1a28a1b608a-0` 4988 ms 绿（`run21.out` 5 行）；真站 diff prompt `run20_real_bot_chat.mjs 52417` 两跑：muse-A `proj-1a28a1b8c80-1` 22846 ms、muse-B `proj-1a28a1bff2a-2` 10638 ms，均 `ASSERTIONS all passed` / `EXIT 0`，`bot-1.md` 含 ```diff 围栏、`out-1.md` = 正文、`state.json` `runs.bot.output.diff` = `--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-old\n+new`（muse-B `files:["a.txt"]`）；留档 `run20.muse-A.out` / `run20.muse-B.out` 各 8 行（覆盖为第 11 次构建两跑）。`VERIFICATION.md` 189174 B 纯 CRLF、`rust/README.md` 纯 CRLF、本文件纯 LF（CR=0）；未 commit。

## § rev29 (P8.14 stream gate in the reply poll + Tier-2 header-chip filter)

### 范围

HEAD `23f01b1`（P8.13），P8.14 全部是工作区未提交改动。复审前 `git status --short`：

```
 M VERIFICATION.md
 M electron/theater.ts
 M rust/README.md
 M rust/apps/desktop/src/bot_cmds.rs
 M rust/crates/musedesk-runtime/src/theater_scripts.rs
 M rust/crates/musedesk-runtime/tests/p2_parity.rs
 M rust/scripts/extract_fences_smoke.mjs
```

`git diff --numstat`：`25/1 VERIFICATION.md`、`11/0 electron/theater.ts`、`42/5 rust/README.md`、`59/9 bot_cmds.rs`、`11/0 theater_scripts.rs`、`5/0 p2_parity.rs`、`20/0 extract_fences_smoke.mjs`；`git diff --check` 无输出（exit 0；LF→CRLF 提示属 `core.autocrlf=true` 正常提示）。只读重跑 `python rust/scripts/gen_theater_scripts.py`：输出 28083 B、sha256 前后均 `f4af6c562d80d4b4de3c8c76c80837d839647c0438c2d46722b090a884237716`，字节完全一致（仅 mtime 被刷新），`git diff` 无变化。

行尾 / 字节（python 二进制计数）：
- `VERIFICATION.md` 196231 B，LF 1487 / CR 1487 / CRLF 1487（纯 CRLF）；
- `rust/README.md` 85171 B，LF 1001 / CR 1001 / CRLF 1001（纯 CRLF）；
- `electron/theater.ts` 40210 B，LF 1014 / CR 1014 / CRLF 1014（纯 CRLF，未混入裸 LF）；
- `rust/apps/desktop/src/bot_cmds.rs` 30620 B，LF 770 / CR 0；`theater_scripts.rs` 28083 B，LF 685 / CR 0；`p2_parity.rs` 22840 B，LF 548 / CR 0；`extract_fences_smoke.mjs` 14604 B，LF 322 / CR 0（均纯 LF，与各自 HEAD 一致）；
- `REVIEW.md` 写前 382995 B，LF 1857 / CR 0（纯 LF）。

### 已核对（PASS）

| 项 | 事实 | 结论 |
|---|---|---|
| 生成一致性 | 重跑 `gen_theater_scripts.py` 字节相同（28083 B，sha256 `f4af6c56…237716`）；`theater_scripts.rs:251` / `:458` / `:459` 与 `theater.ts:15` / `:222` / `:223` 对应（`\n` 经 `ts_unescape` 只把 `\\`→`\`，单 `\n` 原样保留到 Rust 模板，Rust 侧脚本合法） | 一致（仅 mtime 变更） |
| 逐帧数据（muse-A） | `probe_stream_timeline.muse-A.1.jsonl` 71 行、跨 11608 ms；t0 n=1 len 105 exLen 107 带围栏；t+690..2415 n=0 exLen 5 `wendy`；t+1190..2045 busy=true；t+2231 n=1 len 0；t+2683..4527 exLen 0；t+4687 stream=true len 80 exLen 79 无围栏；t+4855 len 82；t+5027 stream=true len 105 exLen 104 无围栏；t+5193 起 stream=false len 105 exLen 107 带围栏（最终） | 文档第 1437 行数字全部对上 |
| 逐帧数据（muse-B） | `probe_stream_timeline.muse-B.1.jsonl` 70 行、跨 11495 ms；t0 n=5 exLen 111 带围栏；t+870..2471 n=0 exLen 4 `haha`；t+177..342 busy=true（发送后旧气泡容器即 busy）；t+1106..1621 busy=true；t+1801 n=1 len 0；t+2648..4209 exLen 0；t+4365 stream=true len 53；t+4547 stream=true len 73 exLen 70；t+4713 stream=false len 86 exLen 101 带围栏；t+4874 exLen 106；t+5029 起 exLen 111 带围栏 | 数字对上，但 t+4713 的 body 说明错（见发现 5a） |
| 稳窗时长 | 按「相邻变化点之差」算：A `wendy` 1993 ms / `""` 2004 ms / 定型 6415 ms；B `haha` 1778 ms / `""` 1717 ms / 定型 6466 ms；文档数字与数据一致（口径见发现 5 末） | 一致 |
| Build 12 留档 | `run21.out` 5 行 `proj-1a28c296fed-0` 5276 ms / `ASSERTIONS all passed` / `EXIT 0`；`run20.muse-A.out` 8 行 `proj-1a28c29a0a5-1` 14758 ms；`run20.muse-B.out` 8 行 `proj-1a28c29f1d6-2` 9184 ms；三者 `state.json` 均存在，`runs.bot.state=done`，两真站 `runs.bot.output.diff` = `--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-old\n+new`（muse-B 另有 `files:["a.txt"]`），artifacts 为 `out-1.md` / `bot-1.md` | 与文档一致 |
| 自动化检查 | `node rust/scripts/extract_fences_smoke.mjs` → `13 passed, 0 failed, 13 total`（含新 `header_chip_is_not_a_reply` / `plain_column_reply_still_selected`）；`cargo test --manifest-path rust/Cargo.toml -p musedesk-runtime --offline --test p2_parity` → `23 passed; 0 failed`；`cargo test --manifest-path rust/Cargo.toml -p musedesk-desktop --offline` → `6 passed; 0 failed`（含新 `reply_poll_waits_for_the_streaming_flag_to_clear`）；`cargo test --manifest-path rust/Cargo.toml -p musedesk-core --offline --test graph_flow` → `35 passed; 0 failed` | 与文档数字一致 |
| 真壳只读复核（当前态） | PID 38144 存活；CDP 53032（muse-A）/ 54594（muse-B）`Edg/154.0.4258.62`，两号当前旁聊打开 `visibleBubbles=0`、`aria-busy` 元素 0 个、可见 `{stream,aria-busy}=true` 0 个；用 `theater_scripts.rs` 当前模板 eval → 两号均 `null`，用 `git show HEAD:theater_scripts.rs` 模板 eval → muse-A `wendy\n空闲中`、muse-B `haha` | 过滤确实生效（修前/修后对照成立） |
| 轮询接线 | `bot_cmds.rs:420-438`：`if reply_is_streaming(&win).await { stable = 0; candidate.clear(); } else { 原 stale/相等两拍 }`；`deadline` 仍在 `:439` 循环尾判；`reply_is_stale` 逻辑未动；`REPLY_POLL_MS=1500` / `REPLY_STABLE_POLLS=2` / `REPLY_TIMEOUT_MS=240000` 未动 | 与文档描述一致（代价见发现 3） |

### 非阻断发现

1. **（中，`electron/theater.ts` 模板里单反斜杠 `\n` 逃逸：Electron 侧 `buildExtractLastReplyScript()` 产出的脚本是语法错误）** — 本轮新增 3 处：`theater.ts:9` 注释里的 `"wendy\n空闲中"`（模板字面量求值后 `\n` 变真换行，把 `//` 注释截断，下一行 `空闲中",` 掉出注释）、`:15` `HEADER_CHIP_RE` 里的 `[^\n]{1,40}\n`（正则字面量跨行非法）、`:223` `!text.includes('\n')`（字符串字面量跨行非法）。同一函数 HEAD 里已有 11 处同类单反斜杠（`:57/:73/:77/:82/:94/:95/:101/:113/:115/:119`，如 `const fenced = '` + 三重反引号 + lang + '\n' + body ...`），所以这不是本轮才坏：我按 TS 模板字面量语义（node `new Function("return `"+body+"`")()` 展开后 `new Function(produced)`）实测 HEAD 与本轮都报 `SyntaxError: Unexpected string`（HEAD 落点 `fenced`，本轮落点同处）。Rust 侧不受影响：`gen_theater_scripts.py` 的 `ts_unescape` 只把 `\\`→`\`，单 `\n` 原样写进 `theater_scripts.rs`，在 Rust 模板里是合法 JS 正则/字符串（这就是 `p2_parity` 能过、真壳能跑的原因）；但文档 `gen_theater_scripts.py:4-5` 声称的两个实现「byte-identical」已不成立，且 `electron/` 一旦真跑这套脚本会直接报错。**建议**：把 `theater.ts` 模板函数里模板内所有 `\n` / `\s` 写成 `\\n` / `\\s`（或整段改用 `String.raw` 并同步 gen 脚本），重跑 gen：本轮 3 处写成 `\\n` 经 `ts_unescape` 后 Rust 输出仍是 `\n`，`theater_scripts.rs` 字节不变；补一条 node 断言「`new Function(produced)` 不抛」，顺带把 HEAD 的 11 处一起清掉。

2. **（低，新增 Tier-2 跳过可能误杀真实短回复 + 对英文/长昵称 chip 留缺口）** — `theater.ts:222`（`theater_scripts.rs:458`）`HEADER_CHIP_RE = /^(?:[^\n]{1,40}\n)?(空闲中|在线|离线|输入中|正在输入|思考中)$/` 会跳过文本恰为 `在线` / `思考中` / `输入中` / `离线` 的真实回复，以及「任意 ≤40 字一行 + 换行 + 状态词」的两行回复；`theater.ts:223`（`theater_scripts.rs:459`）会把任何 `≤24` 字符、单行、且任一祖先 class 含 `pointer-events-none` 的真实短回复整条丢掉 → Tier 2 返回 `null` → 轮询只剩空串直到 240 s 超时（Tier 1 命中时不受影响，真站两号真气泡目前都不在 `pointer-events-none` 内，所以现网未暴露；但 `muse-B` 的 `haha` 正是靠这条规则才被滤掉，说明规则确实在承担正事）。反向缺口：纯昵称（无状态词）若 >24 字符、或英文状态词（`Online` / `Idle` / `Typing…`）都不会被 `HEADER_CHIP_RE` 命中。**建议**：`HEADER_CHIP_RE` 用「首行像昵称且第二行是状态词」的前提保留（把裸状态词单独命中的条件收紧为元素无 `hatch-agent-bubble-bg` 后代且 rect 高 < 60 之类），第二条规则增加祖先几何判断（`closest` 的 `position` 为 absolute/fixed 且高度 < 100）而不是只看 `pointer-events-none` 类名；补 3 条 fixture：Tier2 下 `pointer-events-none` 内的单行真回复、英文状态词 chip、>24 字符裸昵称。

3. **（低，`REPLY_STREAMING_TEMPLATE` 可见性不看祖先 opacity + 失败开放 + 单轮最坏超 9.5 s 才看 deadline）** — `bot_cmds.rs:326-336` 的 `vis()` 只看元素自身 `getComputedStyle().opacity`；`VERIFICATION.md:1440` 自己记录了页面存在 `opacity-0` 的 `pointer-events-none … opacity-0` 列（opacity 不继承、子元素 rect 仍非 0），若流式属性/`aria-busy` 落在这种隐藏列里，`reply_is_streaming` 会永真 → 每轮都 `stable=0; candidate.clear()` → 240 s 后以「等待回复超时」失败。其次 `bot_cmds.rs:338-343` 把 `eval_value` 的 `Err`/超时/非 Bool 一律当 `false`（失败开放，页面卡死时静默退回读截断回复）；再其次 `:419` 先 `sleep(1500)`、`:420` / `:426` 两次各 4 s 超时 eval，`:439` 才查 deadline → 单轮最坏把 240 s 超时拖到 ~249.5 s（原为 ~245.5 s，多了一次 eval）。**建议**：`vis()` 改用 `el.checkVisibility({ opacityProperty: true, visibilityProperty: true })`（WebView2/Edg 154 支持）或向上走祖先查 `opacity`/`visibility`；`reply_is_streaming` 的 `Err` 分支至少区分「脚本异常」与「false」，把异常打到日志/`NodeOutput` 诊断；`deadline` 检查挪到驱动端或把 `sleep` 夹到 `deadline - now`，并在超时错误里带上最后一次 `reply_is_streaming` 结果便于区分「一直流式」与「页面没回」。

4. **（低，新单测自证：`include_str!("bot_cmds.rs")` 里就含断言要搜的字符串，轮询改回旧写法也照样通过）** — `bot_cmds.rs:766-768`：`src.contains("if reply_is_streaming(&win).await {")` 与 `src.contains("candidate.clear();")` 的 needle 在测试源码自身里逐字存在，断言恒真，无法发现轮询分支被回退或 `candidate.clear()` 被删。**建议**：用 `concat!` 拆分 needle（`src.contains(concat!("if reply_is_streaming(&win).await", " {"))`、`concat!("candidate.", "clear();")`），或断言更长的、测试里不会原样出现的整段（含 `} else {` 与 `reply_is_stale` 的顺序），并加一条 `assert!(!REPLY_STREAMING_TEMPLATE.contains("__"))`。

5. **（低，文档/注释与逐帧或只读复核数据不符 3 处）**
   - **5a（`VERIFICATION.md:1438`）**：「t+4713 `stream=false` len 86 exLen 101 已带闭合围栏（body 未流完：`-old` 已有、`+new` 未到）」——数据里 t+4713 的 `exTail`（escaped 长度 110 < 120，未被 `slice(-120)` 截断）是完整的 `改好了，把 old 改成 new。…@@ -1 +1 @@\n` 紧接三重反引号（围栏已闭合），**body 为空**，`-old` 到 t+4874（exLen 106）才出现、`+new` 到 t+5029（111）才出现。修：改为「body 为空（`-old` t+4874 才到、`+new` t+5029 才到）」。
   - **5b（`VERIFICATION.md:1439` / `rust/README.md:890` / `bot_cmds.rs:319`）**：「两号都 / both」在 `stream=false` 之后还有 ~300 ms 尾段增长——只有 muse-B 成立（t+4713 exLen 101 → t+4874 106 → t+5029 111，≈316 ms）；muse-A 在最后一个 `stream=true` 采样 t+5027 时 len 已是最终 105，第一个 `stream=false` 采样 t+5193 即最终 107 带围栏，没有尾段观测。修：改为「muse-B 有 ~300 ms 尾段，muse-A 两采样间已定型」。
   - **5c（`VERIFICATION.md:1452`）**：「修前同一状态返回 `wendy\n空闲中` / `haha\n空闲中`」——对 53032/54594 做只读 CDP 复核，HEAD 模板分别返回 `wendy\n空闲中` 与 **`haha`**（无 `\n空闲中`），与 jsonl muse-B t+870..2471 `exLen 4` 一致（同文件 `:1439` 也写的是 `wendy` / `haha`）。修：muse-B 括号改为 `haha`。
   - **附（极低）**：`:1437-1438` 的稳窗 1993 / 1778 ms 是「相邻变化点之差」；`probe_stream_timeline.mjs` 自己的 `STABLE` 行按「相同样本首末之差」算得 1725 / 1601 ms（A wendy / B haha）。两种口径都 ≥1.4 s，但文档最好注明口径，否则与探针回显对不上。

6. **（极低，探针/直证类证据仍是 stdout-only，未归档到 `verify-shell/`）** — `VERIFICATION.md:1440`（`probe_tier2_choice.mjs` 的 winner class / rect [296,12,112,98] / 祖先 `pointer-events-none absolute inset-x-0 top-0 z-10 h-44` / opacity-0 列）、`:1440` 侧栏旁聊点击时序（一次点 `hatch-chat-switcher-trigger` t+107 ms compose 可见、再点 compose t+155 ms `bubbles:0`）、`:1440` 空闲页属性检查、`:1452` 新模板 `null` 的当次输出：`verify-shell/` 里只有脚本没有输出文件。本轮我只读复核能复现的只有：两号当前 `visibleBubbles=0`、无可见 streaming/busy 元素、新模板 `null` / HEAD 模板 `wendy\n空闲中` 与 `haha`（见 PASS 表）；`probe_tier2_choice` 的 rect/类名/祖先链仍无法从盘面核对。**建议**：后续把这类输出 `> probe_tier2_choice.out` 落盘，与 `.jsonl` 同目录归档。

### 未改 / 状态

`REVIEW.md` 仅第一行 `reviewed-by` 注释改为 rev29 + 本 § 追加（python 二进制读取→decode→处理→encode 写回、纯 LF、写后复核 CR = 0）；未改 `VERIFICATION.md` / `rust/README.md` / `electron/theater.ts` / `bot_cmds.rs` / `theater_scripts.rs` / `p2_parity.rs` / `extract_fences_smoke.mjs` / 仓外 `verify-shell/` 任何文件（只读 CDP 探针写在 `$TEMP`），未 commit、未 push、未 stash、未 kill/重启壳（PID 38144 保持运行）、未跑 run20/run21 driver。实际跑过：`python rust/scripts/gen_theater_scripts.py`（输出字节与工作区一致，sha256 未变，仅 mtime 刷新）、`node rust/scripts/extract_fences_smoke.mjs`（13 passed, 0 failed, 13 total）、`cargo test -p musedesk-runtime --offline --test p2_parity`（23 passed; 0 failed）、`cargo test -p musedesk-desktop --offline`（6 passed; 0 failed）、`cargo test -p musedesk-core --offline --test graph_flow`（35 passed; 0 failed）、`git diff --check`（exit 0）、`$TEMP` 下只读 CDP eval（53032 / 54594）与 node 模板解析探针。写后 `git status --short`：

```
 M REVIEW.md
 M VERIFICATION.md
 M electron/theater.ts
 M rust/README.md
 M rust/apps/desktop/src/bot_cmds.rs
 M rust/crates/musedesk-runtime/src/theater_scripts.rs
 M rust/crates/musedesk-runtime/tests/p2_parity.rs
 M rust/scripts/extract_fences_smoke.mjs
```

### 主线程处理（rev29 之后，commit 前）

rev29 判定 PASS，6 条（1 中 / 4 低 / 1 极低）逐条处理；重跑 16 fixtures / 23 parity / 6 desktop 单测，重编第 13 次构建并在 mock 与真站两号复跑，直证落盘：

- **1（中，`theater.ts` 模板内单反斜杠 `\n` 与裸反引号 → Electron 侧 `new Function(produced)` SyntaxError，HEAD 同病）— 已改 + 验证**：`buildExtractLastReplyScript` 模板内 11 处单反斜杠改为 `\\`（`\n`/`\s` 等）、6 个裸反引号（``` ``` ```）改为 `` \` ``；`gen_theater_scripts.py::ts_unescape` 先把 `` \` `` 还原为反引号再折叠 `\\`→`\`。Electron 侧实际求值出的字符串 `new Function` 解析通过，且与 Rust 模板逐字相同（10701 字符）。
- **2（低，chip 过滤会误杀遮罩外的裸状态词/短回复，且英文状态词与 >24 字符昵称漏网）— 已改实现 + 2 条 fixture**：两条跳过都限到 `el.closest('[class*="pointer-events-none"]') && (HEADER_CHIP_RE.test(text) || (text.length <= 24 && !text.includes('\n')))`（真实气泡在 muse-B 上无此祖先）。新增 `bare_status_word_outside_overlay_is_kept`（`空闲中` 不在遮罩 → 选中）与 `short_reply_outside_overlay_is_kept`（`PONG` → 选中）；英文状态词 / 长昵称的反向漏网未扩大正则，留作已知口径（仅 Tier2 回退路径）。
- **3（低，opacity 祖先不查 / 探针失败当 false 不记录 / deadline 后置）— 已改实现**：`REPLY_STREAMING_TEMPLATE` 的 `vis` 改 `el.checkVisibility({ opacityProperty: true, visibilityProperty: true })`（走祖先 opacity；老运行时退 computed style）并补显式祖先 opacity 遍历；`reply_is_streaming` 改 `Result<bool, String>`，`Ok(true)` 清候选、`Err` 走原两拍并把最后一次错误带进超时消息（`；流式探针失败：{e}`）；轮询顺序改 sleep → deadline → streaming → last_reply（deadline 后不再起 eval）。单测同步断言 `checkVisibility` / `node = node.parentElement` / 错误后缀。
- **4（低，`include_str!` 自证恒真）— 已改测试**：轮询/清候选断言改用 `concat!` 拆 needle（`"match reply_is_streaming(&win)"` + `".await {"`、`"candidate"` + `".clear();"`、`"流式探针失败"` + `"：{e}"`），测试源码本身不再含完整 needle。
- **5（低，文档 3 处与逐帧/复核不符 + 稳定窗口径）— 已改文档**：`VERIFICATION.md` 第十六轮改写 t+4713（body 为空，`-old` 到 t+4874、`+new` 到 t+5029）、尾段增长只属 muse-B（~316 ms；muse-A 最后一个 `stream=true` len 已等于最终 105）、修前 B 逐帧窗是 `haha`（exLen 4，不是 `haha\n空闲中`）；稳定窗同时给探针 `STABLE` 口径（1725 / 1844 ms，B 1601 / 1561）与变化点之差（1993 / 2004，B 1778 / 1717）；`rust/README.md` 同步。
- **6（极低，探针/直证 stdout 未落盘）— 已补落盘**：`verify-shell/probe_chip_live2.mjs` 把两号「点 compose 后 `bubbles:0` + 抽取 `null`」写入 `probe_chip_live.56548.out` / `probe_chip_live.49356.out`；逐帧 jsonl 与 build 12/13 的 `run20.*.out` 留在仓外 `verify-shell/`。

**rev29 修复后的复验**：`node rust/scripts/extract_fences_smoke.mjs` → **16 passed, 0 failed**（含 `extract_script_parses`、`header_chip_is_not_a_reply`、`bare_status_word_outside_overlay_is_kept`、`short_reply_outside_overlay_is_kept`、`plain_column_reply_still_selected`）；`cargo test --manifest-path rust/Cargo.toml -p musedesk-runtime --offline --test p2_parity` → **23 passed**；`cargo test --manifest-path rust/Cargo.toml -p musedesk-desktop --offline` → **6 passed**；`gen_theater_scripts.py` 重生成 `theater_scripts.rs` 28377 B（sha256 `a970c39d…`）；`git diff --check` 无输出。第 12 次构建（rev29 前）跑过 mock `proj-1a28c296fed-0` 5276 ms、muse-A `proj-1a28c29a0a5-1` 14758 ms、muse-B `proj-1a28c29f1d6-2` 9184 ms 均绿；第 13 次构建（kill PID 38144 后 `cargo build --manifest-path rust/Cargo.toml -p musedesk-desktop --offline` 32.24 s，PID 31296，主窗 CDP 51636）：mock `proj-1a28c3640da-0` 5021 ms、muse-A `proj-1a28c366037-1` 20254 ms、muse-B `proj-1a28c36b633-2` 10705 ms 均 `ASSERTIONS all passed` / `EXIT 0`，`state.json` `runs.bot.output.diff` 两号 = `--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-old\n+new`；`probe_chip_live2.mjs` 两号 `bubbles:0` + 抽取 `null`。`VERIFICATION.md` / `rust/README.md` 纯 CRLF，本文件纯 LF（写后 CR=0）。

## § rev30 (P8.15 bubble-identity reply guard: data-muse-pick + data-muse-seen)

**判定：PASS**（7 条：1 中 / 5 低 / 1 极低）

### 范围

HEAD 未动，P8.15 全是工作区改动（`git diff --numstat`：`25/1 VERIFICATION.md`、`14/3 electron/theater.ts`、`43/7 rust/README.md`、`251/43 rust/apps/desktop/src/bot_cmds.rs`、`14/3 rust/crates/musedesk-runtime/src/theater_scripts.rs`）；`git diff --check` 无输出（exit 0；LF→CRLF 提示属 `core.autocrlf=true` 正常提示）。`p2_parity.rs` / `extract_fences_smoke.mjs` 本轮不在 diff 里（已在 rev29 修复轮提交）。

行尾 / 字节（`tr -cd` 计数）：`bot_cmds.rs` 42293 B、LF 1009 / CR 0；`theater_scripts.rs` 28913 B、LF 701 / CR 0；`REVIEW.md` 写前 402018 B、LF 1941 / CR 0（均纯 LF）；`electron/theater.ts` 41078 B、CR 1030 = LF 1030；`VERIFICATION.md` 205360 B、CR 1518 = LF 1518；`rust/README.md` 89730 B、CR 1052 = LF 1052（均纯 CRLF）。

### 已核对（PASS）

| 项 | 事实 | 结论 |
|---|---|---|
| 生成一致性 | 用同一份 `gen_theater_scripts.py`（`OUT` 改到 `$TEMP`，不碰工作区）重生成：28913 B、701 LF、CR 0，与工作区 `theater_scripts.rs` **逐字节相同**；`theater.ts` 三处返回与生成物一致（`markPick(` 3、`formatOut(withFences(markPick(` 3、`withFences(` 3） | 一致（幂等） |
| 模板字节/字符 | `EXTRACT_LAST_REPLY_TEMPLATE` 代入 `MAX_LEN=32000` 后 **11237 字符**（11421 B），`node -e "new Function('return '+ex)"` 解析通过；TS→Rust 经 `ts_unescape` 后字节相同，故 Electron 侧产出与 Rust 模板逐字相同 | 与 `VERIFICATION.md:1473` / `README.md:947` 数字一致 |
| 测试数字 | `node rust/scripts/extract_fences_smoke.mjs` → **16 passed, 0 failed, 16 total**；`cargo test -p musedesk-runtime --offline` → 0+23+13+4+26+13+10+0 全过；`cargo test -p musedesk-core --offline --test graph_flow` → **35 passed**；`cargo test -p musedesk-desktop --offline` → **9 passed**（含 3 条新 `bubble_guard_*`，3 条 `stale_reply_guard_*` 已改 4 参） | 与 `VERIFICATION.md:1476` / `README.md:948-950` 全部对上 |
| 代码结构 | `reply_is_stale(current, baseline, before_bubbles, guard)`（`bot_cmds.rs:442-461`）：空串先判陈旧，`Some(g) => !g.fresh`（不比文本），`None` 走 `current == baseline` + `reply_key` 命中 `before_bubbles`；轮询 `:570` `last_reply` → `:571-575` `read_bubble_guard` → `:576-588` 两拍相等且 `current_id == candidate_id`；流式分支 `:560-562` 同时清 `candidate` 与 `candidate_id`；`candidate_id` 无卡死路径（`guard=None` 时两侧都是 `""`，收敛） | 与文档描述一致 |
| 模板逻辑 | `ASSISTANT_BUBBLES_TEMPLATE`（`:296-318`）跳 `BUTTON` / 含 `textarea, input`、打 `data-muse-seen`、返回 `{count, keys}`；`BUBBLE_GUARD_TEMPLATE`（`:337-356`）按 `window.__musePick` 取回 `[data-muse-pick="<seq>"]`、`stamped` 查自身/祖先/后代、无元素时 `{fresh:false,id:'',picked:false}`、首次见到打 `data-muse-bid` | 逻辑自洽（缺陷见 2/3/4） |
| 真壳只读复核（当前态） | PID **15132** 存活；主窗 CDP **52679**（`Edg/154.0.4258.62`）、muse-A **56628**、muse-B **53681**（与 `VERIFICATION.md:1479` 的端口一致）；两号活页只读 eval `BUBBLE_GUARD_TEMPLATE` → muse-A `{count:1,fresh:true,id:"bid-2",picked:true}`、muse-B `{count:1,fresh:true,id:"bid-3",picked:true}`；`window.__musePick` 64 / 50，`[data-muse-pick]` / `[data-muse-bid]` 各 1 个，`[data-muse-seen]` **0 个** | 守卫脚本在真 WebView2 里可执行、bid 编号与文档叙事一致；`seen=0` 是发现 1 的直接证据 |
| 逐帧数据 | `verify-shell/probe_bubble_guard.muse-A.jsonl` 89 行、跨 14505 ms：t0 n=4（lastLen 105 / exLen 107 带围栏）→ 2869 n=0 → 4378 n=1 → 7189 lastLen 54 → 7615 exLen 107 带围栏 → 8801 `bid-1`；`muse-B.jsonl` 60 行、跨 10119 ms：t0 n=5 `bid-2` lastLen 40 → 791 n=0 → 1621 n=1 → 3367/3508/3648 len 27/47/60 → 4406 `bid-3` lastLen 109 / exLen 111 带围栏 | 与 `VERIFICATION.md:1481-1482` 的数字逐项一致，但结论不成立（见发现 1） |

### 非阻断发现

- **1（中，build 15 的两条真站时间线里 `data-muse-seen` 从未出现——守卫的 `stamped` 恒为 false，`baseline` 也是空串，旧文本规则同样会收下这次回复，所以「第 15 次构建复验了逐字重复」没有成立）** — 逐行核对 `verify-shell/probe_bubble_guard.muse-A.jsonl`（89 行）与 `.muse-B.jsonl`（60 行）：**每一行 `lastSeen` 都是 `""`**；两号的序列都是「旧气泡（4 / 5 个）→ n=0（开旁聊卸载）→ n=1（新气泡）→ 定型 → 首次 `bid`」。也就是说 `mark_assistant_bubbles`（`bot_cmds.rs:540`）执行时页面里 **0 个气泡**，戳集为空、`keys` 为空、`baseline`（`:539`）为空串；新气泡天然没有戳 → `fresh=true`，这次通过和「元素身份」判定无关：把同样的输入交给旧规则 `reply_is_stale(current, "", &[], None)`（`current != ""`、`before_bubbles` 空）也不会判陈旧。第 14 次构建之所以 240 s，是 `current == baseline`（旧气泡抽取文本与本次回复逐字相同，见 `VERIFICATION.md:1466` 自述「t+1930 `lastSeen` 被打戳」= 当时 4 个旧气泡在页面上并被打了戳），两次构建的 DOM 状态并不同：`VERIFICATION.md:1481` 末尾「（第 14 次构建同一场景 240 s 超时）」、`rust/README.md:953`「the same scenario that timed out on build 14」、`README.md:982-983`「build 14 timed out at 240 s on the same scenario」都高估了这次复验。另外 build 14 的 909 行 jsonl 已被 `probe_bubble_guard.mjs:14` 的 `fs.writeFileSync(outPath, "")` 覆盖，盘面无法复核。**建议**：复验挑「旧气泡仍在页面上时发送」的场景（build 14 那种 n=4→5），probe 里加断言 `stamped > 0`（或 `lastSeen != ""`）并把当次 `mark_assistant_bubbles` 的 `count/keys.length` 记进 jsonl；输出文件带构建号/时间戳，别覆盖；文档把「同一场景」改成「同一 prompt 与账号，但旧气泡在发送前已被旁聊卸载，未覆盖到打戳路径，修前规则也会收下」。
- **2（低，`count` 两处都算、Rust 侧一处都不读，且注释把它写成 fallback 证据——`ASSISTANT_BUBBLES_TEMPLATE` 的文档注释是假的）** — `bot_cmds.rs:288-290`：「`keys` + `count` stay as the fallback … a fresh answer always adds a bubble (`count` grows), so the count proves the node is new even when the text repeats」。事实：`count` 是本轮新加的（HEAD 模板只 `return out` 数组，没有 count，"stay" 就不成立）；`BubbleBaseline`（`:427-431`）只有 `ok / token / keys`，`mark_assistant_bubbles`（`:471-494`）只读 `keys`，`parse_bubble_guard`（`:417-423`）连 guard 返回的 `count` / `picked` 也一起丢掉。连带后果：守卫因此没有「答案写进已打戳元素」（占位气泡、就地更新）的逃生口——那种情况 `fresh` 永假，会重演 240 s 死等。**建议**：把 `count` 存进 `BubbleBaseline { ok, token, keys, count }` 并在 `reply_is_stale` 的 `Some(g)` 分支当逃生口用（`!g.fresh && count <= baseline.count && reply_key(current) ∈ before_bubbles` 才判陈旧：既保住逐字重复可收，又能在 React 重挂载丢戳时靠 `count` 增量把旧气泡拦下）；否则删掉 `:288-290` 的 count 说法和两处无用的 `count` 计算。
- **3（低，`BUBBLE_GUARD_TEMPLATE` 里 `const TOKEN = __TOKEN__;` 是死变量，戳检查不比对 token，注释却写「carries the token」）** — `bot_cmds.rs:338` 声明后全文未引用；`:348` 的 `el.closest('[data-muse-seen]')` 只判「有没有戳」；`bubble_guard_script(token)`（`:358-360`）的参数因此无功能；`:285-286`「the old bubble still carries the token」暗示按本轮 token 比对，实际是「任意戳」。当前行为等价（每轮 `mark_assistant_bubbles` 给所有现存气泡重打新戳，所以「任意戳」≡「本轮戳」，而且跨轮残留戳正是想要的语义），但 `:964` 的单测把 `const TOKEN = "m12345";` 钉死，删不掉。**建议**：保留「任意戳」语义，删掉 `TOKEN` 与 `bubble_guard_script` 的参数（或改成 `const TOKEN = null; // unused` 之类不留死参数），注释改成「any pre-send stamp」，单测断言同步删掉；**不要**改成按 token 比对（会让上一轮残留戳失效，旧气泡重新变成 fresh）。
- **4（低，Tier 2 选中含「不可见已打戳气泡」的可见祖先时 `fresh` 恒假 → 240 s）** — `bot_cmds.rs:348` 的 `el.querySelector('[data-muse-seen]')` 不看可见性，而 `mark_assistant_bubbles`（`:307-311`）给**所有** `[class*="hatch-agent-bubble-bg"]` 打戳，连 `opacity-0 pointer-events-none` 的重复列（`theater.ts:9-14`、`VERIFICATION.md:1440` 记录）也打。Tier 1 为空（气泡被隐藏，或被 `isFilteredBubbleText` 滤掉）时 Tier 2 可能选中一个可见祖先，里面同时有已打戳（可能不可见）的旧气泡与新回复——Tier 2 的 `wrapsSingleColoredBubble`（`theater.ts:256-262`）按单个后代文本占比 88% 判，包两个气泡时两个后代都不足 88%，不会被排除 → `stamped=true` 恒定 → 整轮判陈旧。文档只把「Tier 2 可能选中包着旧气泡的祖先」当成加后代检查的理由，没写这条反向风险。**建议**：`stamped` 只认可见后代（`Array.from(el.querySelectorAll('[data-muse-seen]')).some(n => n.checkVisibility ? n.checkVisibility({ opacityProperty: true, visibilityProperty: true }) : n.getClientRects().length > 0)`），或 `mark_assistant_bubbles` 与 extractor 一样先过可见性再打戳；补一条 fixture：可见祖先包「一个隐藏已戳气泡 + 一个新回复」→ 期望 `fresh=true`。
- **5（低，`last_reply` → `read_bubble_guard` 是两次独立 eval、靠页面全局 `window.__musePick` 传话，非原子）** — `last_reply`（`bot_cmds.rs:463-468`）跑抽取器（改 `__musePick` / `data-muse-pick`），`read_bubble_guard`（`:496-501`）再自己读一次全局（`:339-340`），而不是被告知「上一次抽中的 seq」。同一账号 webview 上还有别的抽取器调用者：`theater_cmds.rs:172`（`theater_extract_reply`）、`theater_cmds.rs:226`（`theater_extract_conversation` 的 fallback），都跑 `extract_last_reply_script`；app 前端目前无调用者（只在 `main.rs:516/520` 注册），但 `verify-shell/probe_bubble_guard.mjs` 这类探针每 ~120 ms 就在同一页跑一次抽取器，说明这条路径确实会被外部插进来。插进来且 DOM 同时变化时，守卫描述的元素与 `current` 的来源元素可以不是同一个 → 用新元素的 `fresh=true` 给旧元素文本背书，两拍后收下旧气泡。**建议**：合并成一次 eval（`(() => { const t = <extract>; const g = <guard，seq 用同一次 eval 里的 window.__musePick>; return JSON.stringify({ t, g }); })()`），或让抽取器额外返回 `{ text, seq }`（只加字段、文本不变，Electron 侧可忽略），把 seq 显式传给 guard 脚本，不再读全局。
- **6（低，守卫模板与 `parse_bubble_guard` 没有任何「执行级」测试；脚本一旦报错会静默退回文本规则）** — `bot_cmds.rs:960-990` 只有 `contains(...)` 字符串断言；`rust/scripts/extract_fences_smoke.mjs:19-27` 只跑 `EXTRACT_LAST_REPLY_TEMPLATE`，`p2_parity.rs` 没有守卫断言；`parse_bubble_guard`（`:417-423`）无单测。`read_bubble_guard`（`:496-501`）把 eval 失败一律变成 `None` → `reply_is_stale` 静默走文本规则 → 逐字重复的 240 s 死等原样回来，而全部测试仍绿。**建议**：在 `extract_fences_smoke.mjs` 加 3 条 fixture（① 旧气泡打 `data-muse-seen` + 新气泡 → 跑 `EXTRACT` 再跑 guard，断言 `{fresh:true,id:'bid-1',picked:true,count:2}`；② 只有旧气泡 → `fresh:false`；③ `__musePick` 指向已移除节点 → `{fresh:false,id:'',picked:false}`），再补 4 条 `parse_bubble_guard` 单测（正常 / 缺 `id` / `fresh` 非 bool / `Value::Null`）。
- **7（极低，`bubbles.ok == false` 时的「退回原文本规则」其实只剩 baseline 一条，文档措辞高估了兜底强度）** — `mark_assistant_bubbles` 的 `_ =>`（`bot_cmds.rs:488-492`）在 eval 失败时给 `BubbleBaseline { ok: false, keys: Vec::new() }`，轮询（`:571-575`）于是 `guard = None` 且 `before_bubbles = []` → `reply_is_stale`（`:451-459`）只剩 `current == baseline`。`VERIFICATION.md:1484`「发送前快照失败时退回原文本规则」、`rust/README.md:946`「falls back to the old text rules when the snapshot or the guard probe failed」字面没错，但快照失败时 `keys` 为空，退回的规则里已经没有第十四轮那层气泡键拦截；配上 baseline 被旁聊遮瞎（`:282-286` 记录的场景）旧气泡会立刻被收下。且 `ok=false` 不重试、不留诊断（`probe_err` 只记流式探针）。**建议**：`ok=false` 时重试一次快照（一次 4 s eval），或把失败记进 `probe_err`/超时消息；文档把「退回原文本规则」改成「退回只比 baseline 的弱规则（`keys` 为空）」。

### 未改 / 状态

`REVIEW.md` 仅第一行 `reviewed-by` 注释改为 rev30 + 本 § 追加（python 二进制读取→decode→处理→encode 写回、纯 LF、写后复核 CR = 0）；未改 `VERIFICATION.md` / `rust/README.md` / `electron/theater.ts` / `bot_cmds.rs` / `theater_scripts.rs` / `p2_parity.rs` / `extract_fences_smoke.mjs` / 仓外 `verify-shell/` 任何文件（生成器输出与只读 CDP 探针都写在 `$TEMP`），未 commit、未 push、未 stash、未 kill/重启壳（PID 15132 保持运行）。实际跑过：`git status --porcelain`、`git diff`（全文）、`git diff --stat` / `--numstat` / `--check`、`python`（把 `gen_theater_scripts.py` 的 `OUT` 指到 `$TEMP` 重生成后逐字节比对）、`node` 解析 `EXTRACT_LAST_REPLY_TEMPLATE`、`node rust/scripts/extract_fences_smoke.mjs`（16 passed, 0 failed）、`cargo test -p musedesk-runtime --offline`（0+23+13+4+26+13+10+0）、`cargo test -p musedesk-core --offline --test graph_flow`（35 passed）、`cargo test -p musedesk-desktop --offline`（9 passed）、`tasklist` + `curl http://127.0.0.1:52679|56628|53681/json/list` + 只读 CDP eval（`$TEMP/ro_probe.mjs`、`$TEMP/guard_ro.mjs`）、`node` 逐行解析 `verify-shell/probe_bubble_guard.{muse-A,muse-B}.jsonl`。写后 `git status --short`：

```
 M REVIEW.md
 M VERIFICATION.md
 M electron/theater.ts
 M rust/README.md
 M rust/apps/desktop/src/bot_cmds.rs
 M rust/crates/musedesk-runtime/src/theater_scripts.rs
```

### 主线程处理（rev30 之后，commit 前）

rev30 判定 PASS，7 条（1 中 / 5 低 / 1 极低）逐条处理；补 4 条守卫执行级 fixture（20 passed），重编第 16 次构建并在 mock（run21 + 新增 run22 逐字重复）与真站两号复跑，直证落盘：

- **1（中，build 15 两条时间线 `data-muse-seen` 从未出现 + build 14 jsonl 被覆盖 → 「复验了逐字重复」不成立）— 已改口径 + 补直证**：build 14 的 240 s 直证改为项目事件日志 `node.retrying bot 等待「muse-A」回复超时（240s）`（`VERIFICATION.md` 第十七轮复现段、`rust/README.md` 同改），并写明 `verify-shell/probe_bubble_guard.mjs` 每次 `writeFileSync(outPath, "")` 覆盖同名 jsonl；build 15 两跑改成「旧气泡随开旁聊卸载、未走打戳路径，只证明新元素被判 fresh」。新增 `verify-shell/run22_verbatim_repeat.mjs`：建 mock-R 账号（`/chat?tag=R&reply=CONST-R-REPLY`，`acct-1a28c655fdf-0`）+ `mock-bot-R`，同一账号同一 prompt 连跑两次 → first **4968 ms** / repeat **4991 ms**，两次 `completed`、bot attempt 1、`out` = `CONST-R-REPLY`，跑完 `delete_account`（`deleted:true`）。第 16 次构建真站两号复跑（muse-A `proj-1a28c65e027-3` 8857 ms、muse-B 8771 ms，均 attempt 1、diff 非空），`lastSeen` 仍为空的口径也写进 `VERIFICATION.md`。探针同名覆盖行为本轮未改。
- **2（低，`ASSISTANT_BUBBLES_TEMPLATE` 注释把 `count` 写成 fallback 证据）— 已改注释**：改成「`keys` 只在 guard 探针失败时兜底；`count` 仅诊断」；`count` 两处计算保留但不再声称兜底，`BubbleBaseline` 不加 `count`，逃生口留作下一轮。
- **3（低，`TOKEN` 死变量、注释写按 token 比对）— 已改实现（与 rev30 建议的「任意戳」有偏差，见下）**：`SEL = '[data-muse-seen="' + TOKEN + '"]'`，`bubble_guard_script(token, seq)` 的 `token` 真的进模板。偏差：rev30 建议保留「任意戳」、删 `TOKEN`；主线程改成按本轮 token 匹配。语义差别只在「带旧戳但发送前没被本轮重打」的节点（`mark_assistant_bubbles` 每轮给所有现存 `[class*="hatch-agent-bubble-bg"]` 重打新戳，所以只可能是被快照跳过的 BUTTON / 含输入框容器）——那种节点按 token 判会读成 fresh。此差别已写进 `VERIFICATION.md` 第十七轮「未改 / 仍缺（rev30 后）」与 `rust/README.md` 的 Still open，未再改代码。
- **4（低，Tier 2 可见祖先包「不可见已打戳气泡」时 `fresh` 恒假）— 已改实现 + 1 条 fixture**：后代检查改 `Array.from(el.querySelectorAll(SEL)).some((n) => vis(n))`（`vis` 用 `checkVisibility({ opacityProperty: true, visibilityProperty: true })`，老运行时退 rect）；`extract_fences_smoke.mjs` 新增 `guard_ignores_hidden_stamped_descendant`（可见祖先包一个隐藏已戳气泡 + 新回复 → `fresh=true`）。
- **5（低，`last_reply` → `read_bubble_guard` 两次 eval 靠全局传话）— 已改实现**：`last_reply` 在同一次 eval 里返回 `{ s, seq: window.__musePick || 0 }`（Rust 侧 `Option<(String, u64)>`），`read_bubble_guard(win, token, seq)` 把 `SEQ` 显式传给模板（`const SEQ = <seq>;`，按 `[data-muse-pick="' + SEQ + '"]` 取元素），模板不再读 `window.__musePick`；单测断言 `let (current, seq) = last_reply(&win)`、`read_bubble_guard(&win, &bubbles.token, seq).await`、`seq: window.__musePick || 0`、`const SEQ = 7;`、`[data-muse-pick="' + SEQ + '"]`，并断言 `BUBBLE_GUARD_TEMPLATE` 不含 `window.__musePick`。
- **6（低，守卫模板与 `parse_bubble_guard` 无执行级测试）— 已补 4 条 fixture**：`rust/scripts/extract_fences_smoke.mjs` 用 `grab()` 从 `bot_cmds.rs` 读出 `BUBBLE_GUARD_TEMPLATE` / `ASSISTANT_BUBBLES_TEMPLATE`，替换 `__TOKEN__` / `__SEQ__` / `__MAX_LEN__` 后在 node 里真跑：`guard_fresh_for_new_bubble`、`guard_stale_for_stamped_bubble`、`guard_stale_for_a_stale_seq`、`guard_ignores_hidden_stamped_descendant` → **20 passed / 0 failed**。`parse_bubble_guard` 的 4 条单测未加（`musedesk-desktop` 仍 9 passed），留作下一轮。
- **7（极低，`bubbles.ok == false` 时兜底只剩 baseline）— 已改文档**：`VERIFICATION.md` 第十七轮两处与 `rust/README.md` 改成「快照失败时 `keys` 为空，退回的只剩 `current == baseline` 的弱规则」；`ok=false` 重试/诊断仍未加，记在仍未修。

**rev30 修复后的复验**：`node rust/scripts/extract_fences_smoke.mjs` → **20 passed, 0 failed**；`cargo test --manifest-path rust/Cargo.toml -p musedesk-desktop --offline` → **9 passed**；`cargo test --manifest-path rust/Cargo.toml -p musedesk-runtime --offline` → 0+23+13+4+26+13+10+0；`cargo test --manifest-path rust/Cargo.toml -p musedesk-core --offline --test graph_flow` → **35 passed**；`python rust/scripts/gen_theater_scripts.py` 幂等（`theater_scripts.rs` 28913 B / 701 LF）；`git diff --check` 无输出。第 16 次构建（`cargo build --manifest-path rust/Cargo.toml -p musedesk-desktop --offline` 1m 23s，PID **24832**，主窗 CDP **50479**，muse-A 64995）：mock `run21_mock_smoke.mjs 50479` → `proj-1a28c654ada-0` 5016 ms 绿；`run22_verbatim_repeat.mjs 50479` → first 4968 ms / repeat 4991 ms，两次 `completed` / attempt 1 / `out` = `CONST-R-REPLY`，`ASSERTIONS all passed` / `EXIT 0`（`run22.out`）；真站 muse-A `probe_bubble_guard.mjs 50479 muse-A acct-1a28888b5ad-0` → `proj-1a28c65e027-3` 8857 ms attempt 1 绿（`probe_bubble_guard.muse-A.jsonl` 86 行：0 ms n=4 `bid-1` 同文本 105 / exLen 107 → 749 ms n=0 → 2004 ms n=1 → 4793/4923/5065/5190 ms `busy` 含 true len 49→56→69→82 → 5489 ms len 105 / exLen 107 带围栏 → 5894 ms `bid-2` → 8857 ms 完成）；`run20_real_bot_chat.mjs 50479 '只回复 PONG-B89 …' muse-B` → `proj-1a28c67a4c2-4` 9195 ms 绿（`out-1.md` = `PONG-B89`）；`probe_bubble_guard.mjs 50479 muse-B acct-1a28888b60a-1` → 8771 ms attempt 1 绿（86 行：0 ms n=1 `bid-1` len 40 → 612 ms n=0 → 1458 ms n=1 → 3880/4013 ms `busy` true len 40→60 → 4156 ms exLen 89 带围栏 → 4293 ms `bid-2` → 4560 ms len 109 / exLen 111 → 8771 ms 完成）。两号真站跑里 `lastSeen` 仍全程为空（旧气泡随开旁聊卸载），打戳路径的逐字重复由 mock `run22` 覆盖。`VERIFICATION.md` / `rust/README.md` 纯 CRLF（1530 / 1072 行），本文件纯 LF（写后 CR=0）。

## § rev31 (P8.16 snapshot retry + per-bubble content hash escape hatch + one extra settle poll)

**判定：PASS**（5 条：0 高 / 0 中 / 4 低 / 1 极低）

### 范围

HEAD 仍是 `8802eaf`，本轮全是工作区改动：`git status --short` 只有 4 个文件（`VERIFICATION.md`、`rust/README.md`、`rust/apps/desktop/src/bot_cmds.rs`、`rust/scripts/extract_fences_smoke.mjs`；`REVIEW.md` 由本复审追加）；`git diff --numstat`：`25/1 VERIFICATION.md`、`40/4 rust/README.md`、`180/46 rust/apps/desktop/src/bot_cmds.rs`、`31/4 rust/scripts/extract_fences_smoke.mjs`；`git diff --check` 无输出（exit 0；LF→CRLF 提示属 `core.autocrlf=true` 正常提示）。`rust/crates/musedesk-runtime/src/theater_scripts.rs` 不在 diff 里。

行尾 / 字节（python 二进制计数）：`bot_cmds.rs` 50987 B、LF 1181 / CR 0；`extract_fences_smoke.mjs` 20238 B、LF 432 / CR 0；`theater_scripts.rs` 28913 B、LF 701 / CR 0（与文档一致）；`VERIFICATION.md` 216419 B、CR 1554 = LF 1554；`rust/README.md` 94873 B、CR 1108 = LF 1108（均纯 CRLF）；`REVIEW.md` 写前 423321 B、LF 2000 / CR 0（纯 LF）。

### 已核对（PASS）

| 项 | 事实 | 结论 |
|---|---|---|
| 测试数字 | `cargo test -p musedesk-desktop --offline` → **11 passed**（含 2 条新 `bubble_guard_parse_rejects_malformed_probe_output` / `bubble_snapshot_is_retried_once_and_reported_on_timeout`）；`-p musedesk-runtime --offline` → 0+23+13+4+26+13+10+0；`-p musedesk-core --test graph_flow` → **35 passed**；`node rust/scripts/extract_fences_smoke.mjs` → **22 passed, 0 failed, 22 total**（含 `guard_fresh_when_the_stamped_bubble_is_rewritten_in_place`、`guard_stale_for_a_stamp_without_a_hash`） | 与 `VERIFICATION.md:1512-1514` / `README.md:997-999` 全部对上 |
| 快照结构与重试 | `BubbleBaseline { ok, token, keys, count, err }`（`bot_cmds.rs:483-489`）；`mark_assistant_bubbles`（`:546-583`）同一 token、`for attempt in 0..2`（`:550`）、仅 `attempt == 0` 后 sleep `REPLY_SNAPSHOT_RETRY_MS`（400 ms，`:273`、`:575-577`）、`Ok(other)` 与 `Err(e)` 都记 `last_err`、双失败 `ok:false` + `err:Some`；超时消息（`:694-703`）在 `candidate.is_empty()` 时追加 `；气泡快照失败（已重试 1 次）：{e}`（`:699`）与（`ok` 时）`；发送前气泡 {count} 个`（`:702`）；`reply_is_stale`（`:501-520`）签名不含 count，`Some(g) => !g.fresh`（`:510-511`） | 与文档一致，`count` 只进诊断 |
| 模板哈希 | `ASSISTANT_BUBBLES_TEMPLATE`（`:309-339`）打 `data-muse-seen=TOKEN` 与 `data-muse-h=hash(a + '\u0001' + b)`（`:333`；a=`key(innerText)`、b=`key(textContent)`）；`BUBBLE_GUARD_TEMPLATE`（`:365-409`）`owner = el.closest(SEL) || Array.from(el.querySelectorAll(SEL)).find((n) => vis(n)) || null`（`:395`）、`hOld = owner.getAttribute('data-muse-h') || ''`（`:398`）、`hNow = hash(key(owner.innerText) + '\u0001' + key(owner.textContent))`（`:399`）、`fresh = hOld !== '' && hOld !== hNow`（`:400`）、返回 `{ count, fresh, id, picked: true }`（`:408`），缺元素时 `{ count, fresh: false, id: '', picked: false }`（`:388`）；两模板的 `WS` 正则 / `key` / `hash` 块**逐字符相同**（node 比较 `true`）；代入占位符后 `new Function` 各自解析通过（guard 1773 字符、base 1044 字符）；`__MAX_LEN__` / `__TOKEN__` / `__SEQ__` 各只出现 1 次 | 哈希口径两端一致 |
| `bubble_guard_script` 调用者 | 只有 `read_bubble_guard`（`:593`）与单测（`:1073`）两处；`.replace("__MAX_LEN__", ...)` 在 `__TOKEN__` / `__SEQ__` 之前（`:411-416`） | 无遗漏调用者 |
| 轮询 `need_stable` | 初始 `REPLY_STABLE_POLLS`（2，`:646`），`Ok(true)` 分支置 `REPLY_STABLE_POLLS + 1`（3，`:659`）并清 `stable` / `candidate` / `candidate_id`；全文只有这两处写 `need_stable`（没有误复位）；受理判据 `stable >= need_stable`（`:682`）；从没见过流式的轮次保持两拍（mock `run21` 4997 ms 两拍不变） | 与文档一致 |
| `parse_bubble_guard` | `:473-478` 只读 `fresh`（bool）与 `id`（str），`count` / `picked` 丢弃（`picked:false` 时模板已给 `fresh:false`，行为等价）；新单测 `:1111-1139` 覆盖正常 / 陈旧 / 缺 id / `fresh` 非 bool / `id` 非串 / `Value::Null` 6 例，实测通过 | 一致 |
| 单测针脚非套套 | `bubble_snapshot_is_retried_once_and_reported_on_timeout`（`:1141-1159`）的 4 条 `concat!` 针脚用脚本核对：拼好后的 4 个字符串在测试自身源码里**都不连续出现**，且在全文件各只出现 1 次（即只有真代码能满足）；`reply_poll_waits_...` 的 3 条 `need_stable` 针脚同理 | 针脚不套套（断言本身见发现 5） |
| smoke fixture 21/22 | `mkGuard` 补 `__MAX_LEN__`（`extract_fences_smoke.mjs:269`）；fixture 21（`:306-318`）先 `eval(mkBase())` 给 `#old` 打 `data-muse-seen`+`data-muse-h`，再改 `#old` 的 `textContent`，再 `run(stage.innerHTML)`（`data-muse-h` 是普通属性，随 innerHTML 序列化保留：新节点上是「旧哈希 + 新文本」），最后对活页 `#old` 跑 guard：实测 `fresh=true`；若 `data-muse-h` 丢失或 guard 仍是「有戳即陈旧」，fixture 21 会得 `fresh=false` 而失败；fixture 22（`:320-330`）只有 `data-muse-seen` 无哈希 → `fresh=false` | fixture 21 非空转，真在验哈希 |
| 第 17 次构建产物（仓外 `verify-shell/`） | `run21.out` → `proj-1a28c9b4d22-0` 4997 ms / completed；`run22.out` → first 5013 ms / repeat 4962 ms，两次 completed、`bot:["done",1,""]`、`out` = `CONST-R-REPLY`、`cleanup deleted:true`、`ASSERTIONS all passed` / `EXIT 0`；`probe.b17.museA.log` → `proj-1a28c9c3282-5` 8853 ms、`run:["done",1]`、`diff` 非空、`samples: 66`、`firstBidAt: 7343`；`probe.b17.museB.log` → `proj-1a28c9ce8d9-8` 13394 ms、`run:["done",1]`、`diff` 非空、`samples: 120`（log 里 `firstBidAt: 6` 是旧气泡上的 `bid-1`，文档口径取 jsonl 的 8902 ms `bid-2`，一致）；`run20.b17.A.log` → `proj-1a28c9c7066-6` 9218 ms、`out-1.md` = `PONG-P89`；`run20.b17.B.log` → `proj-1a28c9c9ebc-7` 11793 ms、`out-1.md` = `PONG-B89` | 与 `VERIFICATION.md:1516-1521` / `README.md:1000-1005` 逐项一致 |
| jsonl 逐帧复核 | node 逐行解析：`probe_bubble_guard.muse-A.jsonl` **66 行**、跨 11499 ms：0 ms n=4 lastLen 105 / exLen 107 带围栏 → 722 n=0 → 2597 n=1 → 4423 len 54 `stream=["true"]` → 4558/4700/4842 len 93/95/105 `stream=["true"]` → 5104 len 105 / exLen 107 带围栏 → 7333 `bid-1`（5251→7333 之间有 2.08 s 采样空档）→ 8853 完成；`muse-B.jsonl` **120 行**：0 ms n=5 `bid-1` → 717 n=0 → 1679 n=1 → 4888 len 109 `stream=["true"]` → 7768 n=2 len 34 `busy` true → 8048/8213 len 40/60 → 8342/8485/8622 exLen 101/106/111 带围栏 → 8902 `bid-2` → 13394 完成；两文件**每一行 `lastSeen` 都是 `""`** | 文档时间线与盘面逐项一致（归因见发现 1；`lastSeen` 见发现 4） |
| `count` 逃生口换成哈希 | rev30 建议的 `count` 逃生口改成本轮每气泡哈希，可接受且更对：`count` 只能和 `keys` 配对，而 `keys` 取自 `innerText`/`textContent`（无围栏），抽取器输出经 `withFences` 回插 ```lang 围栏与换行，`reply_key(current)` 永远不等于旧 `keys`（第 14 次构建的死等正是这条），所以 `count` + `keys` 修不了「就地改写」；哈希两端都取自同一 DOM 属性、且判在抽取器抽中的那个元素上，`count` 仍只作超时诊断 | 可接受 |
| 仓外脚本 | `verify-shell/run22_verbatim_repeat.mjs:36-42` 现在 `bot.accountId !== acc.id` 就删掉重建 `mock-bot-R`；该文件不在仓库 diff 里；`VERIFICATION.md:1511` 对 bug（`unknown account: acct-1a28c655fdf-0`）与修法描述一致 | 一致 |

### 非阻断发现

- **1（低，muse-A 探针的 `bid-1` 时间不是「多出来的那一拍」——那一跑走的是两拍路径，文档把 +1.4 s 归因错了）** — `VERIFICATION.md:1517`「**7333 ms `data-muse-bid="bid-1"`（比第 16 次构建的 5894 ms 晚 ~1.4 s，就是多出来的那一拍）**」与 `rust/README.md:1005-1006`「the muse-A probe's guard id lands at t+7.33 s vs t+5.89 s on build 16, i.e. the extra poll」都不成立。逐帧：`probe_bubble_guard.muse-A.jsonl` 在 5251 ms 的采样里 `lastId` 仍是 `""`，7333 ms 的采样里已是 `bid-1`，即 `data-muse-bid` 是 app 的守卫在 (5251, 7333] 之间的某次轮询打上的（守卫在 `fresh` 判定后无条件打 bid，`bot_cmds.rs:401-407`）；该轮询同时是候选首次成立（新气泡无戳 → `fresh=true`，`stable=0`），而工程 `done.at` 在 **8853 ms**，距候选成立最多 3602 ms。按 `REPLY_POLL_MS = 1500`，`need_stable = 3` 需要候选后再等 3 次轮询（≥4.5 s，即 ≥9751 ms 才会收），所以这一跑 `need_stable` 是 **2**（候选约 5.8 s、7.3 s `stable=1`、8.8 s `stable=2` 收）；app 的轮询恰好没撞上 4423–4978 ms 的流式窗口（`stream=["true"]` 只在 4423/4558/4700/4842 采样出现），所以没触发 `+1`。另外 5251→7333 ms 之间有 2.08 s 采样空档，与 build 16 的 5894 ms 做单点相减本身也不可比。真正证明多一拍的盘面证据是 muse-B：`bid-2` 8902 ms → `done` 13394 ms = **4492 ms ≈ 3 × 1.5 s**（两拍只会在 ~11902 ms 收，实际晚了 1.5 s）。**建议**：muse-A 那段改成「5104 ms 定型，bid-1 在 7333 ms 采样首次出现（5251→7333 ms 采样空档），8853 ms 完成 = 两拍路径（这一跑轮询没撞上流式窗口，`need_stable` 保持 2）」；把「多出来的那一拍」的证据挪到 muse-B 的 8902→13394 ms；`rust/README.md:1005-1006` 同改。
- **2（低，静默容忍的绝对数字差一拍，三处同错）** — `bot_cmds.rs:270`「covered up to `REPLY_STABLE_POLLS * REPLY_POLL_MS` of silence (3 s with the extra poll)」：公式是改前的值（2 × 1.5 s = 3 s），括号里的「with the extra poll」应是 `(REPLY_STABLE_POLLS + 1) * REPLY_POLL_MS` = **4.5 s**；`VERIFICATION.md:1508`「静默容忍从 1.5 s 提到 3 s」与 `rust/README.md:995`「covered up to 3 s of silence instead of 1.5 s」同样每处少 1.5 s。按代码（`:646` 候选成立时 `stable=0`，`:682` `stable >= need_stable` 才收）候选读出后还要等 `need_stable` 个 `REPLY_POLL_MS`：改前 **3.0 s**、改后 **4.5 s**；`rust/README.md:977` 的「+1.5 s latency」是对的。`VERIFICATION.md:1524` 旧句「停顿 ≥1.5 s 的截断文本仍会被当稳定回复收下」也是改前口径，未随本轮更新。**建议**：注释改成 `(REPLY_STABLE_POLLS + 1) * REPLY_POLL_MS`（4.5 s），两份文档把 1.5/3 改成 3/4.5，`:1524` 那句改成「≥4.5 s」。
- **3（低，`rust/README.md` 第十七轮段落留下自相矛盾的旧句 + `Next` 条目描述过时）** — `rust/README.md:975-978`：「...needs three equal reads (covers a 3 s tail after `streaming=false`, +1.5 s latency) and the ~316 ms tail after `streaming=false` is still only covered by the two equal polls.」前半句说三拍、后半句说「仍只靠两拍」，后半句是 rev30 的旧文没删，同段还重复了第十八轮段落的内容；`rust/README.md:1032-1033`「so `reply_is_stale` only asks whether that element existed before the send」在本轮之后也不完整（`Some(g)` 分支现在还比 `data-muse-h`）。**建议**：删掉 `:977-978` 的旧从句（或改成「covered up to `need_stable * 1.5 s`」），`:1033` 改成「asks whether that element existed before the send and, if it carries this round's stamp, whether its content hash changed」。
- **4（低，哈希逃生口把「旧气泡任何文本变动」都当新回复，误收路径未写进文档；真站 0 证据）** — `bot_cmds.rs:397-400`：`fresh = hOld !== '' && hOld !== hNow`，只要带本轮戳的属主内容变了就判 `fresh`。这既是本轮要的逃生口，也是一条新的误收路径：抽取器取最后一个可见气泡，若旧气泡因非回复原因改了 `innerText`/`textContent`（例如代码块复制按钮文案从「复制」变「已复制」、markdown/公式重渲染、时间戳或 aria 文案渲染进气泡），旧气泡就翻成 `fresh`，稳定 `need_stable` 拍后被当答案收下——把第 14 次构建的 240 s 死等换成了可能收旧答案。另外两端都用 `key()`（去全部空白 + 截到 `MAX_LEN` 32000），只改空白或改在 32000 字符之后的变动哈希看不见。盘面事实：`muse-A.jsonl` 66 行、`muse-B.jsonl` 120 行**每行 `lastSeen` 都是 `""`**（旧气泡随开旁聊卸载），所以这条路只在 fixture 21/22 上验过、真站一次都没走到；`VERIFICATION.md:1523`「未改 / 仍缺」只写了「真站没有复现过就地改写」，没写上面这条反向风险与裁剪盲区。**建议**：把误收路径与「空白 / 32k 之后不可见」补进 `VERIFICATION.md` 第十八轮未改/仍缺与 `rust/README.md` 的 Still open；若想收紧，可只在属主就是抽取器抽中的元素本身（`el.closest(SEL) === el`）时启用哈希逃生口（就地改写就是这种形状），Tier 2 祖先命中时仍按陈旧处理；并让 `verify-shell/probe_bubble_guard.mjs` 把 `data-muse-h` 记进 jsonl 以便真站复验。
- **5（极低，`bubble_snapshot_is_retried_once_and_reported_on_timeout` 的 struct 断言恒真、没验证「`count` 不参与受理」）** — `bot_cmds.rs:1149-1158`：`let b = BubbleBaseline { ..., count: 3, ... }; assert!(!b.ok); assert_eq!(b.count, 3);` 只是把结构体字面量再念一遍（只验字段存在，编译期就成立）；测试名里的「reported on timeout」只靠 `:1146-1147` 两条源码字符串存在性断言，没有任何断言阻止将来把 `bubbles.count` 传进 `reply_is_stale`（`count` 目前只在 `:702` 的超时消息里用）。**建议**：删掉恒真的两行，换成钉住调用点的断言（如 `assert!(src.contains(concat!("reply_is_stale(&current, &baseline, &bubbles.keys, guard", ".as_ref())")));`）。

### 未改 / 状态

`REVIEW.md` 仅第一行 `reviewed-by` 注释改为 rev31 + 本 § 追加（python 二进制读取 → decode → 修改 → encode 写回；写后复核 CR = 0、结尾恰好一个 `\n`）；未改 `VERIFICATION.md` / `rust/README.md` / `rust/apps/desktop/src/bot_cmds.rs` / `rust/scripts/extract_fences_smoke.mjs` / `theater_scripts.rs` / 仓外 `verify-shell/` 任何文件；未 commit、未 push、未 stash；未重启 / 未 kill 第 17 次构建的壳（只读 `curl http://127.0.0.1:51282/json/list` 确认主窗 CDP 51282 仍存活，标题 `MuseDesk`、`tauri.localhost`），未改账号簿。

实际跑过：`git status --short`、`git diff`（全文 535 行）、`git diff --stat` / `--numstat` / `--check`、`cargo test --manifest-path rust/Cargo.toml -p musedesk-desktop --offline`（11 passed）、`-p musedesk-runtime --offline`（0+23+13+4+26+13+10+0）、`-p musedesk-core --offline --test graph_flow`（35 passed）、`node rust/scripts/extract_fences_smoke.mjs`（22 passed / 0 failed）、python 二进制字节 / LF / CR 计数、node 独立解析两个模板（`new Function` + 逐字符比较 `WS`/`key`/`hash` 块 + 占位符计数）、python 核对 `concat!` 针脚非套套、node 逐行解析 `verify-shell/probe_bubble_guard.{muse-A,muse-B}.jsonl`（66 / 120 行）并重算时间线、`cat` 六份 `.out` / `.log` 与 `run22_verbatim_repeat.mjs` 片段、`curl http://127.0.0.1:51282/json/list`。

未复核 / 无法复核：`cargo build` 的 1m 51s 与 PID 32752 / CDP 51282 的启动过程（只有 `curl` 证明 51282 当前存活、文档记的端口一致，无构建日志）；`run22` 的旧 bug 现象本身（`unknown account: acct-1a28c655fdf-0`）只看到修后的脚本与文档叙述，无当时的失败日志；真站 `lastSeen` 非空场景（两号都是空，本轮没有覆盖打戳 + 就地改写的真站证据）。

### 主线程处理（rev31 之后，commit 前）

rev31 判定 PASS，5 条（0 高 / 0 中 / 4 低 / 1 极低）逐条处理；只改文档与一条测试断言，行为代码未动，故未重编（第 17 次构建的直证仍对应同一行为）：

- **1（低，把 muse-A 探针 `bid-1` 7333 ms 说成「多出来的那一拍」不成立；真正证明多一拍的是 muse-B）— 已改文档**：`VERIFICATION.md` 第十八轮与 `rust/README.md` Eighteenth pass 改成——muse-A 第 17 次构建流式窗 ~0.68 s（4423→5104 ms）整段落在两次 1.5 s 轮询之间，`reply_is_streaming` 没采到 `true`，`need_stable` 仍是 2（7333 ms `bid-1` → 8853 ms 完成）；muse-B 8902 ms `bid-2` → 13394 ms = +4492 ms ≈ 3 × 1.5 s 才是 `need_stable = 3` 生效的那一拍。并把「流式窗短于轮询间隔会整段漏采」记进两份文档的仍未修。
- **2（低，静默容忍数字每处少一拍：稳定窗是 `need_stable` 个轮询间隔 = 3.0 s / 4.5 s，不是 1.5 s / 3 s）— 已改文档 + 注释**：`bot_cmds.rs` `REPLY_STABLE_POLLS` 注释改成「candidate 那次读 + `need_stable` 次相同 = `need_stable * REPLY_POLL_MS` 静默（两拍 3.0 s，见过流式 4.5 s）」；`VERIFICATION.md` 第十八轮改动段与开头方向、`rust/README.md` Eighteenth pass 同步；第十六/十七轮里「≥1.5 s」的旧口径在第十七轮仍未修与缺口段改成 ≥3.0 s 并注明当时少算一个间隔。
- **3（低，README 第十七轮段与 Next 段留有旧句）— 已改**：第十七轮 `Still open` 里误挂的第十八轮长句换回「~316 ms 尾段只靠等拍规则（两拍 3.0 s；第十八轮对见过流式的回合提到 4.5 s）」；Next 第二条「`reply_is_stale` only asks whether that element existed」改成「asks whether that element existed before the send and whether its content hash changed since」，并在该条末尾补第十八轮摘要（快照重试 + 诊断、内容哈希逃生口及其任意变动/去空白/截断的反向风险、多一拍与 4.5 s/漏采）。
- **4（低，哈希逃生口把旧气泡任何文本变动都判 fresh，且 `key()` 去空白 + 截 32000 让空白/超长变动不可见；真站无该路径证据）— 已改文档**：`VERIFICATION.md` 第十八轮未改/仍缺与 `rust/README.md` Eighteenth pass 的 Still open 都写明这条反向误收风险（复制按钮文案、markdown 重渲染也算变动；`key()` 去空白 + 截 32000）以及「只有 fixture 21/22 证据，两号真站 jsonl 每行 `lastSeen` 均为空」。
- **5（极低，`bubble_snapshot_is_retried_once_and_reported_on_timeout` 里 `assert!(!b.ok)` / `assert_eq!(b.count, 3)` 恒真，且没有断言挡住把 `bubbles.count` 传进 `reply_is_stale`）— 已改测试**：删掉恒真断言与无用的 `BubbleBaseline` 字面量，改成三条源码断言——`reply_is_stale(&current, &baseline, &bubbles.keys, guard.as_ref())` 存在、`reply_is_stale(&current, &baseline, &bubbles.count` 不存在、`if let Some(e) = &bubbles.err {` 存在（needle 仍用 `concat!` 拆开）。

**rev31 修复后的复验**：`cargo test --manifest-path rust/Cargo.toml -p musedesk-desktop --offline` → **11 passed**；`node rust/scripts/extract_fences_smoke.mjs` → **22 passed, 0 failed**；`git diff --check` 无输出；`git status --short` 为 5 个文件（`REVIEW.md`、`VERIFICATION.md`、`rust/README.md`、`rust/apps/desktop/src/bot_cmds.rs`、`rust/scripts/extract_fences_smoke.mjs`）。行尾：`VERIFICATION.md` LF 1554 = CR 1554、`rust/README.md` LF 1119 = CR 1119（纯 CRLF）；`REVIEW.md` LF 2043 / CR 0、`bot_cmds.rs` LF 1180 / CR 0（纯 LF）。本轮行为代码在 rev31 后只改了注释与测试断言，未重编，第 17 次构建的直证（run21 4997 ms、run22 5013/4962 ms、muse-A 8853 ms、muse-B 13394 ms、run20 A 9218 ms / B 11793 ms）仍对应同一行为。

## § rev32

复审对象：工作区未提交的 P8.17（`git diff`）：`rust/apps/desktop/src/bot_cmds.rs`（300 ms tick 轮询 + `bodyKey` 正文哈希 + 测试）、`rust/scripts/extract_fences_smoke.mjs`（fixture 23–25）、`VERIFICATION.md`（第十九轮 + 缺口段）、`rust/README.md`（Nineteenth pass + Next）。仓外证据：`verify-shell/run21.b18.out`、`run22.b18.out`、`run23.b18.log`、`probe.b18.museA.log`、`probe.b18.museB.log`、`probe_bubble_guard.{muse-A,muse-B}.jsonl`、`run20.b18.{A,B}.log`、`mock_muse.py`、`run23_inplace_rewrite.mjs`。

### 逐项核对

| 项 | 事实 | 结论 |
| --- | --- | --- |
| tick 首读时机 | `ticks_since_reply = 0u32`（`bot_cmds.rs:683`）、`sleep(REPLY_TICK_MS)`（`:685`）、`< REPLY_TICKS_PER_POLL(5)` 就 `continue`（`:709-710`）、第 5 拍才读（`:716`）→ 首次回复读仍在 1.5 s（名义），只多 4 次探针往返 | 一致 |
| `Ok(true)` 后整拍后延 | `:698-702` 置 `need_stable = REPLY_STABLE_POLLS + 1`、清 `stable` / `candidate` / `candidate_id`、`ticks_since_reply = 0` → 下一次完整读在该拍后第 5 拍（1.5 s 名义），与旧节奏等价 | 一致 |
| deadline 位置 | `:685` sleep → `:687` `>= deadline` break → `:690` eval；`continue` 回循环头必先过 deadline；超时过冲从 ≤1.5 s 降到 ≤300 ms | 一致（完整读那两拍仍不复查 deadline，旧行为） |
| 两模板 `bodyKey` 是否逐字相同 | 脚本抽取比较：`key`（165 B）/ `hash`（178 B）/ `bodyKey`（462 B）/ `skip` 单行两处 `identical: true`（`:333-344` vs `:403-414`）；快照 `hash(bodyKey(el))`（`:355`）与 guard `hash(bodyKey(owner))`（`:433`）同一元素、同一 `key`/`hash` | 一致 |
| 跳过规则 | `getAttribute('data-copy-exclude') !== null` 覆盖无值 / `="true"` / `="1"`；`walk` 在 `skip(n)` 处 `return` 不收集子树，`<span class="contents"><button>` 的 button 会被截断；`indexOf('hatch-md-code-header')` 是子串匹配（可接受） | 一致 |
| 抽取器仍读 button/header | fixture 23/25 的 `got` 以 `OLD-REPLY\n已复制 · 12 行\n已复制` 开头，收窄只作用于哈希，文档已如实写明（`VERIFICATION.md:1533`） | 一致 |
| `ticks_since_reply = 0;` count 断言非套套 | 该字面量全文 2 处（`:702`、`:712`）都在生产代码；测试用 `concat!` 拆针不自匹配 | 非套套（位置断言见发现 5） |
| `src.find` 顺序断言 | 针未拆，但生产行在文件前部（偏移 ~30025 / ~30411）先命中 → 当前有效；生产行被删时两针都会命中测试自身且顺序仍成立 → 会空过 | 见发现 5 |
| smoke 23/24/25 | 实跑 `26 passed, 0 failed, 26 total`（主线程补 fixture 26 后）；23 在旧哈希下必挂（改 header/button 文案改变 `innerText`/`textContent` 哈希）、24 旧哈希下也 `fresh=true`（反向对照）、25 旧哈希下必挂；`run(stage.innerHTML)` 重解析保留 attribute（`data-muse-seen` / `data-muse-h` 随 innerHTML 序列化） | 一致（24 为对照项；26 补裸 button） |
| 文档数字 vs 证据 | 29819 / 249 / 488 ms（4 采样）/ 253 ms（3 采样）/ 11355 / 109 / 5769→5771 见发现 3 / 6255 / 4987 / 5003+4996 / 5017 / `INPLACE-b` / `proj-1a28cd06a92-7` / `proj-1a28ccf2457-5` 11152 / `proj-1a28ccf70f0-6` 10154 / `CONST-R-REPLY` / `cleanup deleted:true` / `ASSERTIONS all passed` `EXIT 0`：逐项与 `.out` / `.log` / `.jsonl` 对上（唯一错数是 5769） | 见发现 3 |
| 行尾 / 空白 | `git diff --check` 无输出；`git ls-files --eol`：`VERIFICATION.md` / `rust/README.md` = `w/crlf`（CR = LF 无混合），`bot_cmds.rs` / `extract_fences_smoke.mjs` = `w/lf`（CR 0） | 干净 |

### 非阻断发现

- **1（低，探针在 `Ok(true)` 与 `Err` 之间交替时完整读会被饿死）** — `bot_cmds.rs:691-712`：`Ok(true)` 臂把 `ticks_since_reply` 清 0，`Err` 只 `+= 1`，若两者交替（例如页面在重载与流式之间抖动），`ticks_since_reply` 永远到不了 5，`last_reply` 一次都不跑直到 240 s 超时；旧实现 `Err` 当拍就触发一次完整读。**建议**：加独立 `err_ticks`（`Err` 累加、`Ok(false)` 清零、满 5 拍强制读一次并清零），或 `Err` 臂不清 `ticks_since_reply`。
- **2（低，稳定窗时长缺拍距漂移，`4.5 s + 1.5 s = 6.0 s` 解释不了 6.255 s）** — `VERIFICATION.md:1540` 与 `rust/README.md` Nineteenth pass：拍距 = 300 ms + 一次探针 eval 往返，实测 `P_eff ≈ 1.58 s`（两份 jsonl 的 `doneWall − 首个 bid` = 4749 / 4729 ms = `need_stable × P_eff`，期间 len / id / exLen 全程恒定无候选重置）。`need_stable = 2` 的区间 (3.17, 4.75] s 装不下 5771 ms（要 `P_eff ≥ 1.92 s`），3 的区间 (4.75, 6.33] s 两个值都在内——结论不变，但文档的算式要补 `P_eff`。
- **3（低，一处数字算错）** — muse-A「距末次正文变化 5769 ms」应为 **5771**（`doneWall 1797658648066 − 24157`；文档锚点 +3 ms 后 29925 − 24154 = 5771）。`VERIFICATION.md:1540` 与 `rust/README.md` Nineteenth pass 同错；muse-B 的 6255 自洽。
- **4（低，「流式窗 ≥300 ms 必被采到」偏强）** — 采样间隔 ~127 ms，观测跨度 488 ms 的上一拍 23010 / 下一拍 23762 为 false → 真窗 ∈ (488, 752) ms；muse-B 253 ms 的上一拍 4674 / 下一拍 5177 为 false → 真窗 ∈ (253, 503) ms。拍距实测 ≈316 ms，253 ms 的窗**不保证**被采到，muse-B 那跑是靠 `done − 首个 bid` 反推确认的。**建议**：文档改成「长于一个拍距（≈300 ms + 探针往返）才保证采到」，并把 `done − bid ≈ 3 × 1.58 s` 这条更硬的证据写进去。
- **5（低，新增/沿用的断言强度）** — (a) `ticks_since_reply = 0;` 只数个数（count == 2），删掉 `Ok(true)` 臂的重置、在别处补一个仍会过；建议加位置断言（在 `need_stable = REPLY_STABLE_POLLS + 1;` 后 300 字节内）；(b) `src.find("if ticks_since_reply < REPLY_TICKS_PER_POLL")` 与 `src.find("let (current, seq) = last_reply(&win)")`（`bot_cmds.rs:1248-1249`）及 `:1148-1149` 两处 `find` 的针未拆，生产行被删时会命中测试自身且顺序仍成立 → 空过；改 `concat!` 拆开；(c) 缺 `continue` 分支与「deadline 在 `match reply_is_streaming` 之前」的顺序断言；(d) 缺「`Err` 不再立即触发读」的断言。
- **6（低，fixture 23 没独立触发 `tagName === 'BUTTON'` 规则）** — fixture 23 的 `<button>` 包在 `data-copy-exclude="1"` 里，祖先 skip 先命中；`BUTTON` 规则与无值 `data-copy-exclude` 都没被任何 fixture 独立覆盖。**建议**：补一条「无 `data-copy-exclude` 包裹的裸 `<button>` 改文案仍 stale」。
- **7（极低，jsonl 时间锚点未说明）** — 文档毫秒数把首个采样当 t=0，比 `wall` 原值小 3 ms（muse-A，`firstNewAt=3`）/ 6 ms（muse-B，`firstNewAt=6`）；建议在真壳复验段注明锚点。
- **8（极低，构建期数字无落盘 + 两处表述不精确）** — `40.88 s` / PID `16788` / CDP `57509` / PID `28860` 在 `verify-shell/` 下 grep 不到（终端输出）；`mock_muse.py` 的 mtime（13:39:27）晚于 `run21`/`run22`（13:36），即 `?inplace=1` 只在 `run23` 生效，文档把「mock 服务重启」写在 setup 行容易误读；`rust/README.md` 的「runtime 0+23+13+4+26+13+10+0, graph_flow 35」是沿用上一轮（本轮未动 runtime/core）；「真站实测回合耗时没变长」证据不足（muse-A 9.22→11.15 s、muse-B 13.39→10.15 s，被站点流式时长主导）。
- **9（极低，`.gitattributes` 缺，非本轮引入）** — `core.autocrlf=true` 且无 `.gitattributes`，别人重新 checkout 会把 `bot_cmds.rs` / `extract_fences_smoke.mjs` 变 CRLF，破坏「代码 LF」约定；建议另开一轮加 `*.rs` / `*.mjs` `eol=lf`、`*.md` `eol=crlf`。
- **10（极低，`parts.join(' ')` 在 32000 截断边界会多算空格）** — `key()` 先去空白再截断，空格本身被 `WS` 去掉，但 `join(' ')` 让 `t.length` 多出 `节点数 - 1`，正文 >32000 且重渲染改变节点数时两端哈希可能不同 → 假 fresh；改 `join('')` 零成本消除该边界。真站回复远短于 32000，未观测到。

### 未改 / 状态

`REVIEW.md` 仅第一行 `reviewed-by` 注释改为 rev32 + 本 § 追加（python 二进制读 → decode → 写回；写后复核 CR = 0、结尾恰好一个 `\n`）；未改任何源码 / 文档 / 仓外脚本；未 commit、未 push、未 stash；未重启 / 未 kill 壳（只读 `verify-shell/` 的 `.out` / `.log` / `.jsonl`）。

实际跑过：`git diff` / `--stat` / `--check`、`git ls-files --eol`、`node rust/scripts/extract_fences_smoke.mjs`（25 passed / 0 failed，主线程补 fixture 26 后 26/26）、python 逐字符比较两模板的 `key`/`hash`/`bodyKey`/`skip`、python 核对 12 条模板断言与 5 条源码断言针、python 解析 `probe_bubble_guard.{muse-A,muse-B}.jsonl`（249 / 109 行）重算时间线与 `done − 首个 bid`、`cat`/`grep` 各 `.out` / `.log`、`grep -rn` 核构建期数字无落盘。`cargo test` 未跑（只读约束，不写 `target/`），但 11 条 `#[test]` 与「11 passed」数目相符。

未复核 / 无法复核：`cargo build` 的 40.88 s 与 PID / 端口（无构建日志）；`run23` 之前的 mock 实例是否与新 `mock_muse.py` 一致（mtime 推断只 `run23` 用了新代码）；真站「就地改写」场景（两号 `lastSeen` 仍全空）。

### 主线程处理（rev32 之后，commit 前）

rev32 判定 PASS，10 条（0 高 / 0 中 / 6 低 / 4 极低）逐条处理；改了一处行为代码（`err_ticks`）、测试、smoke fixture 与文档，并重编第 19 次构建复跑：

- **1（低，`Err` 与 `Ok(true)` 交替饿死完整读）— 已改代码**：`bot_cmds.rs` 新增 `let mut err_ticks = 0u32;`（`:684-685` 注释写明 `Ok(true)` 清 `ticks_since_reply` 而 `Err` 不清）；`Err` 臂 `err_ticks += 1`、`Ok(false)` 臂 `err_ticks = 0`；tick 门改成 `if ticks_since_reply < REPLY_TICKS_PER_POLL && err_ticks < REPLY_TICKS_PER_POLL { continue; }`，过门后两者一起清 0。
- **2（低，稳定窗缺拍距漂移）— 已改文档**：`VERIFICATION.md` 第十九轮 muse-A / muse-B 两段补 `P_eff ≈ 1.58 s`（`doneWall − 首个 bid` = 4749 / 4729 ms = `need_stable × P_eff`）、`need_stable = 2` 的 (3.17, 4.75] s 装不下 5771 ms、3 的 (4.75, 6.33] s 两者都在内；`rust/README.md` Nineteenth pass 同步（同一算式 + `P_eff`）。
- **3（低，5769 → 5771）— 已改**：`VERIFICATION.md` 第十九轮 muse-A 段与 `rust/README.md` Nineteenth pass 都改成 5771 ms。
- **4（低，「≥300 ms 必被采到」偏强）— 已改文档**：改动段改成「长于一个拍距（300 ms + 一次探针 eval 往返，实测 ≈316 ms）」；muse-A 段写明观测跨度 488 ms、相邻采样 23010 / 23762 为 false → 真窗 ∈ (488, 752) ms；muse-B 段写明 253 ms 短于拍距、靠 `done − 首个 bid` 反推；缺口段那句「均被 tick 采到」补上「（muse-B 的 253 ms 短于拍距，靠 `done − 首个 bid` 反推）」。
- **5（低，断言强度）— 已改测试**：`reply_poll_waits_for_the_streaming_flag_to_clear` 加 `Ok(true)` 臂重置的位置断言（`need_stable = … + 1;` 之后 300 字节内出现 `ticks_since_reply = 0;`）、`err_ticks` 三条断言（声明 / `+= 1` / `&& err_ticks < REPLY_TICKS_PER_POLL {`）、tick 门后紧跟 `continue` 的跨行断言、deadline 检查在 `match reply_is_streaming(&win)` 之前的顺序断言；`:1148-1149` 与新增的两处 `src.find` 针全部改成 `concat!` 拆开；`if ticks_since_reply < REPLY_TICKS_PER_POLL {` 旧断言同步成 `… _PER_POLL &&`。
- **6（低，裸 button fixture）— 已加**：`extract_fences_smoke.mjs` 新增 fixture 26 `guard_stale_when_only_a_bare_button_label_changes`（`OLD-REPLY<button>复制</button>` → 改按钮文案 → `fresh=false`），实跑 **26 passed, 0 failed**；fixture 24 注释标明是反向对照（旧哈希下也成立）。
- **7（极低，锚点）— 已注明**：`VERIFICATION.md` 真壳复验段头加「jsonl 的 `wall` 以首个采样为 t=0，两号 `firstNewAt` 分别 3 / 6 ms，故下文毫秒数比 probe 日志里的 wall 原值小 3–6 ms」。
- **8（极低，构建期数字 / 重启位置 / 沿用 / 真站耗时）— 已改文档**：VERIFICATION 真壳复验段头注明「构建期 PID / 耗时 / 端口来自终端输出，未落盘」；「重启 mock 服务（PID 28860）」移到 `run23` 那一句（`mock_muse.py` 的 `?inplace=1` 只对 `run23` 生效）；`rust/README.md` 写「runtime 0+23+13+4+26+13+10+0 and `graph_flow` 35 unchanged (no runtime/core edits this pass)」与「Build-time PIDs / durations are terminal output and were not written to disk」；「实测回合耗时没变长」改成「mock 5 次跑同值（4.99–5.02 s），真站耗时被站点流式时长主导，分不出 tick 开销」。
- **9（极低，`.gitattributes`）— 未改（非本轮范围）**：记入下一轮候选（`*.rs` / `*.mjs` `eol=lf`、`*.md` `eol=crlf`）。
- **10（极低，`parts.join(' ')` 截断边界）— 未改代码，已入档**：两份文档的「未改 / 仍缺」都写明「空格会被 `key()` 的 `WS` 去掉，但 32000 字符截断前会多算 `节点数 - 1` 个字符，正文 >32000 且重渲染改变节点数时两端哈希可能不同（未改成 `join('')`，见 rev32 发现 10）」，真站回复远短于 32000，未观测到。

**rev32 修复后的复验**：`cargo test --manifest-path rust/Cargo.toml -p musedesk-desktop --offline` → **11 passed**；`node rust/scripts/extract_fences_smoke.mjs` → **26 passed, 0 failed**；`git diff --check` 无输出。因改了行为代码（`err_ticks`），重建第 19 次构建（**23.60 s**，PID **39176**，主窗 CDP **54939**）并复跑：mock `run21` `proj-1a28cd83131-0` 4998 ms、`run22` 4957 / 4962 ms（`CONST-R-REPLY`，attempt 1）、`run23` `proj-1a28cd87cad-3` 4976 ms（`INPLACE-b`）；真站 muse-A `proj-1a28cd8dfba-4` 34515 ms（`PONG-P89`）、muse-B `proj-1a28cd9a2a2-5` 41579 ms（`PONG-B89`），全部 `ASSERTIONS all passed` / `EXIT 0`、attempt 1。行尾：`VERIFICATION.md`、`rust/README.md` 纯 CRLF；`REVIEW.md`、`bot_cmds.rs`、`extract_fences_smoke.mjs` 纯 LF。

## § rev33

结论：**FAIL**（高 0 / 中 3 / 低 6）。代码主体逻辑、测试断言字符串、文档里的数字 / 项目 id / 耗时、行尾格式都与实测一致；不通过的原因是发现 1–3（一处逻辑覆盖缺口 + 两处文档把未证实的事说成已证实 / 自相矛盾）。

- **1（中，发送后补拍只覆盖空快照）** — `bot_cmds.rs` 补拍条件 `is_muse_host(&account.url) && (!bubbles.ok || bubbles.count == 0)`：换号后历史气泡分多批渲染时，快照先看到 1 个气泡就 break，之后才渲染出来的旧气泡没戳，抽取器取最新气泡 → `fresh=true` → 旧气泡被当回复。建议 muse.ai 上发送后无条件 `stamp_bubbles`（幂等），或同步修正注释与文档表述。
- **2（中，「B1 已修」与正文矛盾）** — `VERIFICATION.md` 把上一版「B1 未复现」改成「B1 第二十轮修」，而同一文件第二十轮正文写「B1 在真站复现了，但重拍不足以覆盖它」，缺口段仍写「真站仍未修」。建议改为「做了缓解，真站 run25 仍复现」。
- **3（中，「消息被吞」与「落进线程」冲突）** — 同一句既写两条 user 消息（说明首轮 prompt 已被接收）又写「发送时站点尚未就绪（消息被吞）」；且「800 ms 内还没渲染完」被紧随其后的「注」自己否掉（0 气泡也是新开旁聊的合法空态）。README 的「a page that is still painting」同属未证断言。建议只写观测到的，把三种解释并列。
- **4（低，README Next 段说 mock `run24` 证了发送后补拍）** — mock 的 host 是 127.0.0.1，`is_muse_host` 为 false，补拍在 mock 上根本不跑；run24 的戳来自发送前 300/500 ms 重拍。建议改成「mock 证明的是发送前重拍；补拍只有源码断言覆盖」。
- **5（低，`absorb_late_bubbles` 成功后不清 `base.err`）** — `base.ok=false` + late 成功时超时会同时输出「气泡快照失败（已重试 1 次）：旧错」和「发送前气泡 N 个」，诊断说错 pass。建议 late 成功清 err（或单列 `late_err`）。
- **6（低，补拍复用带 400 ms 重试的 `stamp_bubbles`）** — 补拍首拍失败后 400 ms 重试窗内到达的真回复会被打戳并整轮判 stale；发送前重拍最坏路径 ≈25 s 且不在 240 s 预算内。建议补拍单次、发送前重拍加总上限。
- **7（低，测试纯 grep、缺行为断言）** — 删生产行会 panic 不会误过，但掏空 `break;`、去掉循环里的重拍、`stamp_bubbles` 内部改用新 token 都测不出；补拍分支在 mock 被 host 闸挡、真站未观测到救回，零行为覆盖。建议把「是否需要重拍」抽纯函数并加行为断言 + 位置断言。
- **8（低，`data-muse-h` / `data-muse-pick` 归属写成两跑都采到）** — 实测只在 `late=400` 采到 h / pick，`late=700` 只记了 seen。建议标注。
- **9（低，run25 日志缺 attempt 1 error）** — 文档引用的 run25 attempt 1 错误串、事后 DOM 的 `data-muse-seen` / `data-muse-h`、线程 URL 只出现在 `_doc_p818.py`，`run25.<target>.out` 里没有（runs 的 error 字段是重试后终态空串），盘面无法独立复核。建议 run25 落盘时把 attempt 1 的 error 与事后 DOM 查询一并写入。

核查过但不成立的疑点（空快照重拍循环的 break 位置与 `empty_retries` 计数、重拍换 token 的残留戳、`absorb_late_bubbles` 语义与测试一致、`baseline` 取在重拍之前不构成假通过、`inject_message` 失败时的戳无残留、mock 上 host 闸为 false、`run24 late=700` 的鉴别力（无重拍时 OLD-LATE 后入列成为最后一个气泡 → out 必为 OLD-LATE）、8 条断言串逐字命中、文档数字 / 项目 id / 耗时、常量 15 s / 450 ms / 4 s、行尾）均记录在案，未发现问题。

## § rev34

结论：**PASS**（高 0 / 中 0 / 低 4）。

rev33 九条逐条状态：

1. 已修 — `bot_cmds.rs` 在 `if is_muse_host(&account.url) {` 下无条件 `stamp_bubbles_once(&win, &bubbles.token)` + `absorb_late_bubbles`，不再以 `!ok || count == 0` 为条件，源码断言钉住。
2. 已修 — `VERIFICATION.md` 改为「B1 第二十轮做了缓解（空快照重拍 + 发送后补拍），真站 run25 仍复现，见第二十轮」，与正文一致。
3. 已修 — 第二十轮 muse-A 段改为 (a)(b)(c) 三种未区分解释并列；README 同步为 observed facts only。
4. 已修 — README Next 段明确 mock `run24` 证的是发送前重拍，补拍 host-gated、mock 不跑、真站未观测到救回。
5. 已修 — late 成功时 `base.ok = true`、`base.err = None`、`base.count = base.count.max(late.count)`；测试断言 count == 2 与 `base3.err.is_none()`。
6. 已修 — 新增 `stamp_bubbles_once` → `stamp_bubbles_tries(win, token, 1)`，`mark_assistant_bubbles` → `stamp_bubbles_tries(win, &token, 2)`；旧包装无残留引用。
7. 已修 — 新增 `snapshot_needs_retry` 纯函数 + 行为测试三态；循环体顺序 / `break;` / `stamp_bubbles_once` 体内单次 / `if attempt + 1 < tries` 才 sleep 均有断言。
8. 已修 — 两处文档注明 `data-muse-h=i9484l` / `data-muse-pick=3` 只在 `late=400` 一跑采到。
9. 已修 — 改引 `run20.b21.A.log` / `run20.b21.B.log` / `run20.b21.A2.log`（A 含 `node.retrying`「「muse-A」输入框加载超时…」原文）。

新发现（均为低）：

- **1（低，诊断文案对单次补拍不成立）** — `absorb_late_bubbles` 在 late（单次、未重试）失败时把 err 挂到 `base.err`，超时会输出「气泡快照失败（已重试 1 次）：{e}」且可能与「发送前气泡 N 个」同时出现。建议文案去掉「已重试 1 次」并按 `ok` / `err` 二选一，或单列 `late_err`。
- **2（低，补拍无诊断）** — 补拍成功且 `late.count != base.count` 时没有记录，误打戳事后不可查（`inject_message` 内已有 140 ms sleep + 一次 eval，补拍 eval 再几十毫秒 → 回复前约 150–250 ms 内出现的气泡会被打戳；build 21 三个正常真站回合未观测到误打戳）。建议加 `；补拍气泡 {before}→{after}` 诊断。
- **3（低，测试数与三条新测试的归属）** — 两处把 14 passed 与三条新测试写在 build 20 / 「改动」段，读起来像 build 20 就有 14 条；`snapshot_needs_retry` 与 count=max / 清 err 是 rev33 修订（build 21）才加的。建议把三条新测试与 14 passed 移到第 21 次构建段，或把 build 20 的测试数单独标出。
- **4（低，`REPLY_EMPTY_SNAPSHOT_MS` 注释只提 0 气泡）** — 行为是 `!(ok && count > 0)`，快照失败同样触发重拍，注释未提。建议补「or fails outright」。

其它核对结果（无问题）：build 21 数字与留档逐一相符（38.60 s / PID 8052 / CDP 57849；run21 5933 ms；run22 5936 / 4998 ms；run23 4990 ms `INPLACE-b`；run24 6331 ms / 6638 ms 均 `LATE-REPLY`；run20 真站 141689 ms / 39696 ms / 10668 ms 与三个 `PONG-*`）；14 条 `#[test]` 与「14 passed」一致；新增断言与源码缩进 / 子串逐条匹配；`bot_cmds.rs` 全 LF、两份文档全 CRLF、`git diff --check` 干净、工作区仅这三个文件被改。

### 主线程处理（rev34 之后，commit 前）

rev34 判定 PASS，4 条低；本轮处理：

- **3（低，测试归属）— 已改文档**：`VERIFICATION.md` 的「改动」段测试条目改成 build 20 时点（**13 passed**，两条新测试、当时断言是 count 相加 / `if bubbles.ok && bubbles.count > 0 {`），把 `snapshot_needs_retry` 行为测试、count=max、清 `base.err`、14 passed 移到「rev33 复审后的修订（第 21 次构建）」段；`rust/README.md` 的 `Twentieth pass` 段改成「Tests at build 20: … 13 passed … After rev33 … reports 14 passed」，`Next` 段 14 passed 后面注明 adds `snapshot_needs_retry_covers_failed_and_empty_snapshots_only` + 更新的断言。
- **1（低，诊断文案）— 未改，入档**：超时文案仍是「气泡快照失败（已重试 1 次）」+「发送前气泡 N 个」，已在 VERIFICATION「未改 / 仍缺」写明措辞不准、`ok` 与 `err` 可能同时输出。
- **2（低，补拍无诊断）— 未改，入档**：`late.count != base.count` 时没有诊断，已在「未改 / 仍缺」写明误打戳事后不可查；下一轮候选（和 #1 一起改要动代码 → 需重编 + 复跑）。
- **4（低，`REPLY_EMPTY_SNAPSHOT_MS` 注释）— 未改，入档**：注释只提 0 气泡；同样记入「未改 / 仍缺」（纯注释改动未重编，避免再起一次构建）。

rev34 之后只改了 `VERIFICATION.md` / `rust/README.md` 两份文档（CRLF，`git diff --check` 无输出），未改源码 / 未重编 / 未重跑。行尾：`REVIEW.md`、`bot_cmds.rs` 纯 LF；两份文档纯 CRLF。

## § rev35

结论：**FAIL**（中 4 / 低 4）。

### 逐条状态（对应任务 1–4）

- 改动范围：仅 `bot_cmds.rs` / `VERIFICATION.md` / `rust/README.md` 三个文件；`git diff --check` 无输出；`bot_cmds.rs` 纯 LF，两份文档纯 CRLF；`cargo test --manifest-path rust/Cargo.toml -p musedesk-desktop --offline` **15 passed**（实测）；`cargo test -p musedesk-runtime --offline` **23 + 13** passed（另有 4 / 26 / 13 / 10 测试二进制）；`node rust/scripts/extract_fences_smoke.mjs` **26 passed**。
- 停滞补发可达性：可达，只在 `other` 臂（`bot_cmds.rs:798-843`）执行；`continue`（`:806-808`）在 `REPLY_TICKS_PER_POLL`(=5) 拍内跳过补发检查，所以实际触发点是 `stall_at` 之后第一个整读拍（≈30.0–31.5 s + 补拍耗时）。`saw_streaming = true;` 全文件仅 `:791` 一处（测试 `:1534` 的 `count()==1` 亦证）。`candidate` 只在 `Ok(true)` 臂 `:794` 清零，stale 分支 `:822` 不清，所以「一直没回」时保持为空，补发条件成立；正常回合只要出现非陈旧回复 `candidate` 即非空，不会触发。慢回合（思考 >30 s 且流式标记未置）会误触发，这一点文档已在「未改 / 仍缺」写明，不算新发现。
- 无死代码 / 未用变量：`before_late`(:752) 在 `if is_muse_host` 内被读、`late_added`(:860) 被读、`resends`/`stall_at`/`saw_streaming` 均被读；`HANDOFF_COMPOSER_TIMEOUT_MS` 导入已删，runtime 里仍被 handoff 使用（`handoff.rs:12`）。

### 中

1. **README 段落被写坏（文档损坏）** — `rust/README.md:1147` 变成 `: the shell must be started from a background shell with`，「Launch note (this sandbox)」前缀被新插入的 Twenty-first pass 段吞掉（`git diff` 的 `-Launch note (this sandbox): the shell must be started...` → `+...page.` + `+: the shell must be started...`）。现在这一段以孤立冒号开头。
2. **Build 22 的 mock 数字 / project id 与所引留档不符** — `VERIFICATION.md` 第二十一轮「真壳复验（第 22 次构建，45 s 版）」把 `run21.b22.out` / `run22.b22.out` / `run23.b22.log` / `run24.b22.400.log` / `run24.b22.700.log` 当留档引用，但留档内容是第二次复跑（workspace 里 `proj-1a28d379510-6`…`proj-1a28d381927-b`）：
   - run21：文档 `proj-1a28d36c52d-0` **5902 ms**，留档 `proj-1a28d379510-6` **5898 ms**；
   - run22：文档 **5881 / 4978 ms**，留档 **5900 / 4969 ms**；
   - run23：文档 `proj-1a28d372651-3` **4968 ms**，留档 `proj-1a28d37e972-9` **4973 ms**；
   - run24 late=400：文档 `proj-1a28d374549-4` **6700 ms**，留档 `proj-1a28d37fdaf-a` **6665 ms**；
   - run24 late=700：文档 `proj-1a28d37676d-5` **6904 ms**，留档 `proj-1a28d381927-b` **6486 ms**。
   文档数字对应的项目目录确实存在（`proj-1a28d36c52d-0` 等，ts 1797665506–5489，`project.json`/`state.json` 可查），但它们的日志已被第二次复跑覆盖；`rust/README.md:1134-1135` 与 `VERIFICATION.md` 缺口行引用的也是这组数字。应改引留档那一跑，或注明「首次数字来自已被覆盖的日志，留档为复跑」。
3. **新核心行为没有行为测试，只有源码文本断言** — `cold_start_wait_and_stall_resend_are_wired_into_the_turn`（`bot_cmds.rs:1509-1539`）全是 `assert_eq!(常量)` + `include_str!` 子串/位置断言，没有任何路径会执行补发分支。锚点本身唯一且绑在真实源码上（`if !inject_message(&win, &prompt, true).await {` 仅 `:743` 一处、`Ok(true) => {\n                // Still writing` 仅 `:784` 一处、`saw_streaming = true;` 仅 `:791` 一处），能挡住删块 / 改常量，挡不住逻辑反转（例如把整块挪进 `Ok(true)` 臂、或把 `candidate.is_empty()` 换成别的条件，子串仍在即通过）。`VERIFICATION.md` 写「只有单测 + 源码断言」把文本断言说成了单测。
4. **重复注入的下游后果未处理、也未写入文档** — 补发在 `:839` 直接再发同一 prompt，没有重新打戳，也没有任何抑制第二条回复的手段；若站点其实收到了第一发（只是 30 s 还没开始写），第二条回复可能在回合已返回之后才落地。下一回合对同一账号若 `open_new_side_chat` 没有真正开出新会话（文档自承该行为在 muse.ai 未断言），下一回合的 pre-send 快照会给这条仍在增长的气泡打戳，而内容哈希逃生口把「已打戳但文本变了」判为 fresh（`:544-547`），于是上一轮补发产生的第二条回复会被当成本轮回复收下。VERIFICATION 只写了「会重复注入（线程里已有两条同 prompt 的记录）」，没写这个跨回合误归属风险。

### 低

1. **`late_added` 在发送前快照失败时会虚报** — `bot_cmds.rs:752-759`：base 快照失败时 `before_late = 0`、`bubbles.ok` 被补拍置 true，`late_added = late.count`；这些气泡其实是发送前就存在的（只是快照没看见），文案却写「补拍新增 N 个气泡」。
2. **补发结果被丢弃且照常计数** — `bot_cmds.rs:839-840` `let _ = inject_message(&win, &prompt, true).await;`，注入失败也 `resends += 1`，超时诊断「停滞补发 1 次」不区分成败，等于唯一一次补发被静默吃掉。
3. **`before_late` 对非 muse host 是空读** — `:752` 放在 `if is_muse_host` 之前，非 muse host 恒为 0 且不参与任何计算（无编译警告，纯归属/风格）。
4. **VERIFICATION 措辞** — 第二十一轮「改动」段写「`Ok(true)` 臂第一行 `saw_streaming = true;`」，实际前面还有 4 行注释（`:785-790`），它是第一条语句而非第一行。

### 其它核查结果（相符，无问题）

- Build 23 全部相符：`run21.b23.out` `proj-1a28d43840f-2` 5899 ms；`run24.b23.700.log` `proj-1a28d439c76-3` 9378 ms `LATE-REPLY`；`run20.b23.A.log` `proj-1a28d420c2d-0` 72182 ms attempt 1 `PONG-C23A`；`run25.b23.muse-A.log` `proj-1a28d434457-1` 10284 ms attempt 1 `PONG-SW-A`（`ASSERTIONS all passed` / `EXIT 0`）。
- Build 22 真站三份留档相符：`run20.b22.A.log` `proj-1a28d3b8899-d` 11775 ms `PONG-C22B`；`run20.b22.A2.log` `proj-1a28d3c19d5-0` 47556 ms `PONG-C22C` attempt 1；`run20.b22.B.log` `proj-1a28d3ced80-1` 76286 ms，attempt 1 报「「muse-B」输入框加载超时，请确认已登录并处于对话页」→ attempt 2 `PONG-C22D`，`bot-2.md`、dispatches 4 / events 11、`EXIT 1`，与文档一致。
- 首跑网络不可达那次：文档自认「控制台留档，日志被下一次热跑覆盖」，未冒充留档；项目目录 `proj-1a28d3858e9-c` 的 `state.json` / `events.jsonl` 可佐证 `attempt: 2`、`state: failed`、错误文案「「muse-A」输入框加载超时…」，但 92189 ms 这个数字无文件留档（文档已注明，可接受）。
- 「未实测」标注总体诚实：`VERIFICATION.md` 的「未改 / 仍缺」与缺口行、`rust/README.md` 都写明「停滞补发真站没触发过 / never fired live」，没有把补发写成已验证。
- 常量/文案/测试计数：`FIRST_COMPOSER_TIMEOUT_MS = 90_000`、`REPLY_STALL_RESEND_MS = 30_000`、`REPLY_STALL_MAX_RESENDS = 1` 与文档一致；旧文案「气泡快照失败（已重试 1 次）：{e}」已从源码与测试断言中移除（只在 `:1538` 以拆分 `concat!` 形式留在否定断言里）；`#[test]` 共 15 条，与「15 passed」一致。

### 主线程处理（rev35 之后，commit 前）

rev35 判 FAIL（中 4 / 低 4），逐条处置：

- **中 1（README `Launch note (this sandbox)` 前缀被吞）— 已修**：插入 Twenty-first pass 段时把锚点里的前缀一起替换掉了，现恢复为 `page.` + 空行 + `Launch note (this sandbox): the shell must be started ...`；`git diff --check` 无输出。
- **中 2（VERIFICATION build 22 mock 数字与留档不符）— 已修**：留档文件是同一构建上带重定向的复跑（`run21.b22.out` 5898 ms `proj-1a28d379510-6`、`run22.b22.out` 5900 / 4969 ms、`run23.b22.log` 4973 ms `proj-1a28d37e972-9`、`run24.b22.400.log` 6665 ms `proj-1a28d37fdaf-a`、`run24.b22.700.log` 6486 ms `proj-1a28d381927-b`），正文改成留档值并注明「更早一次直跑只留在控制台（5902 / 5881+4978 / 4968 / 6700 / 6904 ms）」；README 段与缺口长行同步。
- **中 3（停滞补发零行为测试）— 已修**：判定抽成纯函数 `stall_resend_due(resends, muse, saw_streaming, candidate_empty, past_stall)`（`bot_cmds.rs`，`run_prompt_in_webview` 之前），测试 `cold_start_wait_and_stall_resend_are_wired_into_the_turn` 加六态行为断言（静默 muse 到期 → true；已补 1 次 / 非 muse / 见过流式 / 已读到回复 / 未到期 → false），源码断言改成实参 `is_muse_host(&account.url), saw_streaming,` 与 `candidate.is_empty(), now >= stall_at,`；文档措辞改为「纯函数行为测试 + 源码断言」。`cargo test -p musedesk-desktop --offline` 15 passed。
- **中 4（补发重发同一 prompt、第二条回复可能被下一回合收下）— 未修，入档**：抑制需要给补发后的回复单独打标或按 prompt 匹配，本轮不做；已在 `VERIFICATION.md`「未改 / 仍缺」与 `rust/README.md` still open 写明触发路径（下一回合 pre-send 快照打戳记哈希 → 回复继续增长 → 内容哈希逃生口判 fresh）。本轮未观测到。
- **低 1（`late_added` 在发送前快照失败时把旧气泡报成新增）— 已修**：补拍前取 `before_late` / `pre_ok`（挪进 `if is_muse_host(&account.url) {` 内，兼修低 3 的非 muse 空读），只有前后都快照成功且计数增长才算新增；`!pre_ok` 而补拍成功时输出 `；补拍救回气泡快照`。
- **低 2（`let _ = inject_message(...)` 丢结果）— 已修**：补发写输入框失败计入 `resend_failed` 并放弃这一发（`resends = REPLY_STALL_MAX_RESENDS`），诊断加 `；停滞补发失败 {resend_failed} 次`。
- **低 3（`before_late` 非 muse 空读）— 已修**（同上，变量移入 muse 分支）。
- **低 4（「`Ok(true)` 臂第一行」）— 已修**：两处文档改为「第一条语句」。

源码改动后重编第 24 次构建并复跑：`cargo build -p musedesk-desktop --offline` 37.94 s（无警告），`cargo test -p musedesk-desktop --offline` 15 passed，起壳 PID 38040 / 主窗 CDP 62454，mock `run21`（留档 `run21.b24.out`）与 `run24 late=700`（`run24.b24.700.log`）`ASSERTIONS all passed` / `EXIT 0`，真站 `run20` muse-A 冷窗 `proj-1a28d4ceedc-2` 107064 ms attempt 1 `PONG-C24A`（留档 `run20.b24.A.log`）。

## § rev36

结论：**PASS**（高 0 / 中 0 / 低 4）。rev35 八条：中 1/2/3 与低 1/3/4 已修，中 4 未修已入档，低 2 已修但引入一条新低（见低 1）。

### 逐条状态（rev35 八条）

- **中 1（README `Launch note (this sandbox)` 前缀被吞）— 已修**：`rust/README.md:1158` 恢复为 `Launch note (this sandbox): the shell must be started from a background shell with`，前一行是 Twenty-first pass 结尾 `PONG-C24A`.` + 空行；`grep -n "Launch note" rust/README.md` 全文件仅 `:1158` 一处。
- **中 2（build 22 mock 数字与留档不符）— 已修**：与留档逐项一致 —— `run21.b22.out` `proj-1a28d379510-6` 5898 ms；`run22.b22.out` 5900 / 4969 ms `CONST-R-REPLY`；`run23.b22.log` `proj-1a28d37e972-9` 4973 ms `INPLACE-b`；`run24.b22.400.log` `proj-1a28d37fdaf-a` 6665 ms `LATE-REPLY`；`run24.b22.700.log` `proj-1a28d381927-b` 6486 ms `LATE-REPLY`（均 `ASSERTIONS all passed` / `EXIT 0`）。`VERIFICATION.md:1599-1600`、缺口长行 `:1633`、`rust/README.md:1134-1136` 同步，首跑数字标明「只留在控制台、未落盘」；首跑项目目录 `proj-1a28d36c52d-0` / `proj-1a28d372651-3` / `proj-1a28d374549-4` / `proj-1a28d37676d-5` 盘上存在。
- **中 3（补发无行为测试）— 已修**：`bot_cmds.rs:697-705` 新增纯函数 `stall_resend_due(resends, muse, saw_streaming, candidate_empty, past_stall)`；`:1552-1557` 六态行为断言覆盖每个合取项（`resends<MAX` / `muse` / `!saw_streaming` / `candidate_empty` / `past_stall` 各一假例 + 全真一例）。实参为 `is_muse_host(&account.url), saw_streaming,` 与 `candidate.is_empty(), tokio::time::Instant::now() >= stall_at,`（`:855-861`）。语义核对：`candidate` 只在 `Ok(true)` 臂 `:816` 清空且同臂 `:813` 置 `saw_streaming = true`，stale 分支 `:843-844` 只 `stable = 0` 不清 `candidate` → `candidate_empty && !saw_streaming` 等价于「从未读到非陈旧非空回复」，成立。
- **中 4（补发第二条回复可能落到下一回合）— 未修，已入档**：`VERIFICATION.md:1629`「未改 / 仍缺」与 `rust/README.md:1147-1150` 写明路径（下一回合 pre-send 快照打戳记哈希 → 内容继续增长 → 内容哈希逃生口判 fresh），两处都写明本轮未观测到、真站未触发；`VERIFICATION.md:1625` 也写明「真站没触发过」。按 rev35 的要求（写入文档）成立。
- **低 1（`late_added` 虚报）— 已修**：`:771-780` `before_late` / `pre_ok` 在 `if is_muse_host(&account.url) {` 内取，只有 `pre_ok && bubbles.ok && count > before_late` 才记 `late_added`；`pre_ok=false` 而补拍成功走 `late_rescued`（`:778-779`）。两分支条件以 `pre_ok` 一真一假互斥，不会同时输出。
- **低 2（`let _ = inject_message` 丢结果）— 已修（带出一条新低，见下 1、2）**：`:862-868` 失败计入 `resend_failed`、`resends = REPLY_STALL_MAX_RESENDS` 使 `resends < MAX` 为假，后续不再补发（`stall_at` 仍推进，无害）；`:897-899` 加「；停滞补发失败 N 次」。
- **低 3（`before_late` 对非 muse 空读）— 已修**：`:771` 已移入 `if is_muse_host(&account.url) {` 内。
- **低 4（「`Ok(true)` 臂第一行」措辞）— 已修**：`VERIFICATION.md:1594` 改为「`Ok(true)` 臂第一条语句」，与 `:806-813`（4 行注释后第一条语句）一致；README 无此句（全文件 `saw_streaming` 只在 `:1130` / `:1151` 出现，不涉「第一行」）。

### 低（新发现，均不阻塞）

1. **`resends` 被复用为「已用发数」，补发失败时虚报成功次数** — `:867` 失败分支 `resends = REPLY_STALL_MAX_RESENDS`(=1)，超时诊断 `:894-896` 的 `if resends > 0` 仍输出「；停滞补发 1 次」，紧接 `:897-899` 再输出「；停滞补发失败 1 次」。成功路径这句是成功数、失败路径同一句是尝试数，语义漂移；`VERIFICATION.md:1620` 只写「计入 `resend_failed`、放弃这一发」，没写失败时会同时报「停滞补发 1 次」。建议失败分支不改 `resends`，另用 `resend_spent: bool` 做闸。
2. **「失败即放弃唯一一发」没有任何断言** — `:1567-1569` 只查 `if inject_message(&win, &prompt, true).await {`、`resends += 1;`、`resend_failed += 1;` 三个子串；删掉 `resends = REPLY_STALL_MAX_RESENDS;`（或把它挪出 else）测试仍 15 passed，行为退化成每次到期都再注入（240 s 预算内约 6–7 次），与 `:865` 注释「not retried」和 `VERIFICATION.md:1620`「不再重试」相反。
3. **发送前快照成功 + 补拍失败仍同时输出「气泡快照失败」与「发送前气泡 N 个」** — `absorb_late_bubbles`（`:664-679`）在 `!late.ok` 时只挂 `base.err`、不动 `base.ok`，`:879-884` 两条都打。新加的 `pre_ok` 只用于 `late_added` / `late_rescued`，没用在 err 上；rev34 低 1 的「按 ok / err 二选一」这半条仍开着，而 `VERIFICATION.md:1627`「未改 / 仍缺」未列（只列了「发送前气泡 N 个」的计数口径）。
4. **补发块的调用位置仍只靠子串** — `:1562-1564` 的 `i_inject < i_stall` 比的是首次发送（`:758`）与 `:855`；把整块 `if stall_resend_due(...)` 挪进 `Ok(true)` 臂（`:806-819`，同臂 `:813` 刚把 `saw_streaming` 置 true）后，六态单测与全部子串 / 位置断言照样通过，而补发永不触发。这是 rev35 中 3 注脚的残留：行为测试只覆盖纯函数，调用点仍无位置约束。

### 其它核查结果（相符，无问题）

- `cargo test --manifest-path rust/Cargo.toml -p musedesk-desktop --offline` 实测 **15 passed**（含 `cold_start_wait_and_stall_resend_are_wired_into_the_turn`，0 failed）；编译无源码警告（只有 `~/.cargo/config` 弃用提示）。
- `git diff --check` 无输出；行尾：`bot_cmds.rs` CR=0、`REVIEW.md` CR=0，`VERIFICATION.md` 1663/1663、`rust/README.md` 1291/1291（纯 CRLF）；工作区只有 `REVIEW.md` / `VERIFICATION.md` / `rust/README.md` / `rust/apps/desktop/src/bot_cmds.rs` 四个文件被改。
- build 23 / 24 留档逐条相符：`run20.b23.A.log` `proj-1a28d420c2d-0` 72182 ms attempt 1 `PONG-C23A`；`run25.b23.muse-A.log` `proj-1a28d434457-1` 10284 ms attempt 1 `PONG-SW-A`；`run21.b23.out` `proj-1a28d43840f-2` 5899 ms；`run24.b23.700.log` `proj-1a28d439c76-3` 9378 ms `LATE-REPLY`；`run21.b24.out` `proj-1a28d4ca63c-0` 5897 ms；`run24.b24.700.log` `proj-1a28d4cc10d-1` 4986 ms `LATE-REPLY`；`run20.b24.A.log` `proj-1a28d4ceedc-2` 107064 ms attempt 1 `PONG-C24A`；以上均 `ASSERTIONS all passed` / `EXIT 0`。
- build 22 真站三份相符：`run20.b22.A.log` `proj-1a28d3b8899-d` 11775 ms `PONG-C22B`；`run20.b22.A2.log` `proj-1a28d3c19d5-0` 47556 ms attempt 1 `PONG-C22C`；`run20.b22.B.log` `proj-1a28d3ced80-1` 76286 ms，attempt 1 `node.retrying`「「muse-B」输入框加载超时，请确认已登录并处于对话页」→ attempt 2 `PONG-C22D`、`bot-2.md`、dispatches 4 / events 11、`EXIT 1`，与 `VERIFICATION.md:1601-1604` 一致。
- 换算核对：README 的 5.90 / 4.97 / 6.67 / 6.49 / 9.38 / 47.56 / 76.29 / 72.18 / 10.28 / 107.06 s 均由留档毫秒值四舍五入得到；92.19 s = 92189 ms 的那次文档已自认无文件留档。
- 「未实测」标注诚实：`VERIFICATION.md:1625`（真站没触发过，只有单测 + 源码断言）、`:1629`（补发第二条回复落下一回合只是推断、本轮未观测到）、`rust/README.md:1144-1149` 一致，没有把停滞补发写成已验证。
- 补发块细节：`stall_at` 初值 `:798` 在补拍之后（≈发送后数十毫秒）；补发只在 `other` 臂整读拍触发（`REPLY_TICKS_PER_POLL = 5`、`REPLY_TICK_MS = 300`、`REPLY_POLL_MS = 1_500`）→ 实际 ≈30.0–31.5 s，与文档「发送后 30 s」相符；`resends = MAX` 后 `stall_at` 仍推进是死赋值但无害；`late_added` / `late_rescued` / `before_late` / `pre_ok` 均被读，无未用变量。
- 补拍块重排本身：`before_late` 在 `stamp_bubbles_once` 之后取，但该调用只读 `bubbles.token`、不改 `bubbles`，取值与补拍前相同，无别名 bug；`absorb_late_bubbles` 取 `max(count)` 所以 `late.count < base.count` 时不会出现负增长。

### 主线程处理（rev36 之后，commit 前）

rev36 判 PASS（高 0 / 中 0 / 低 4）。四条低均不改代码，入档为下一轮候选（本轮不再起构建，避免 PASS 后改源码又要复审）：

- **低 1（`resends` 兼作「已用发数」：补发失败时同时输出「；停滞补发 1 次」和「；停滞补发失败 1 次」）** — 不改，入档：`resends` 记的是已消耗的发数（`resend_failed` 是其中失败的），文案可读但两数相加 ≠ 尝试次数；下一轮可把 `resends` 拆成 `resend_ok` / `resend_failed` 或只输出失败那条。
- **低 2（「失败即放弃唯一一发」无断言：删 `resends = REPLY_STALL_MAX_RESENDS;` 测试仍 15 passed）** — 不改，入档：下一轮补一条源码断言（`resend_failed += 1;` 之后紧跟 `resends = REPLY_STALL_MAX_RESENDS;`）。
- **低 3（发送前快照成功 + 补拍失败仍同时输出「；气泡快照失败：{e}」与「；发送前气泡 N 个」）** — 不改，入档：rev34 低 1 的另一半（`absorb_late_bubbles` 失败只挂 err 不清 ok），下一轮把「快照失败」那句改成只在 `!bubbles.ok` 时输出、或区分 pre / late 两条。
- **低 4（补发块位置只靠子串：挪进 `Ok(true)` 臂后六态单测与位置断言照样过）** — 不改，入档：下一轮加一条位置断言，把补发块钉在 `other` 臂内（例如断言 `if stall_resend_due(` 在 `} else {` 之后且在其后的 `}
            }
        }
    }` 之前，或断言它在 `candidate = current;` 之后、`Ok(true)` 臂的 `ticks_since_reply = 0;` 之后）。

本轮不改源码 / 不重编：rev36 核实的构建仍是第 24 次构建（37.94 s，PID 38040，CDP 62454，`musedesk-desktop` 15 passed，mock `run21` 5.897 s / `run24 late=700` 4.986 s，真站 `run20` muse-A 冷窗 `proj-1a28d4ceedc-2` 107064 ms attempt 1 `PONG-C24A`）。行尾：`REVIEW.md`、`bot_cmds.rs` 纯 LF；`VERIFICATION.md`、`rust/README.md` 纯 CRLF；`git diff --check` 无输出。

## § rev37

结论：**PASS**（高 0 / 中 0 / 低 6）。rev36 四条低（1 `resends` 双报、2 失败即放弃无断言、3 `气泡快照失败` 与 `发送前气泡 N 个` 同现、4 补发块位置无约束）逐条落实，未引入高/中。

### 逐条核对

- **语义：失败后不再补发 — 成立**。闸是 `resends < REPLY_STALL_MAX_RESENDS`（`bot_cmds.rs:705`，MAX=1 `:298`），调用点喂 `resend_ok + resend_failed`（`:858-864`）；闸只在和为 0 时开，任一路 +1 后和恒为 1，所以失败分支 `resend_failed += 1;`（`:870`）之后 helper 恒 false，`resends = REPLY_STALL_MAX_RESENDS;` 已删（全文件 `src.count` = 0）。两变量各只会被加一次，和 ∈ {0,1}，u32 无溢出。`stall_at` 在补发后仍重设（`:872`）是死赋值但无害。诊断两句互斥由闸保证（同一时刻至多一个非零）：`:904-909` 各自 `> 0` 才输出。
- **语义：`bubbles.err` 拆名 — 自洽**。`bubbles` 在补拍后不再被改写（`bubbles =` 只在 `:745` / `:756`）；`ok == true && err.is_some()` 的唯一来源是 `absorb_late_bubbles` 在 `!late.ok` 且 `base.ok` 时挂 `base.err`（`:666-670`）→ `:885-890` 打 `；补拍失败：{e}` 并配 `；发送前气泡 N 个`（`:892-894`），不矛盾；`!ok` 时不打气泡数、只打 `；气泡快照失败：{e}`。补拍成功会清 err（`:672-673`）并置 `late_rescued`（`:779-781`），此时 err=None、输出 `；补拍救回气泡快照`（`:901-903`），与「失败才留 err」一致。`气泡快照失败` 全仓只有 `:889` 一个输出点（`grep -rn` 除测试/注释外仅命中 `bot_cmds.rs:889`），没有第二条路径。
- **测试 — 绑真实源码且能挡变异**。`include_str!("bot_cmds.rs")`（`:1568`）；新增 needle 各只命中 1 次：`other => {\n                if let Err(e) = other {`、`Ok(true) => {\n                // Still writing`、`stall_resend_due(\n                    resend_ok + resend_failed,`、`if bubbles.ok {\n                suffix.push_str(&format!("；补拍失败：{e}"));`、`} else {\n                suffix.push_str(&format!("；气泡快照失败：{e}"));`。`i_ok_arm < i_other < i_stall`（`:1578`）确实挡得住把补发块挪进 `Ok(true)` 臂（挪进去后首个 `if stall_resend_due(` 落在 `i_other` 之前，必红）。`!src.contains("resends = REPLY_STALL_MAX_RESENDS;")`（`:1587`）当前不误伤：全文件该串 0 次，测试自身用 `concat!` 拆串所以不自匹配。
- **文档 — 数字与留档一致**：`run21.b25.out` `elapsedMs 6188`、`ASSERTIONS all passed` / `EXIT 0`；`run24.b25.700.log` `7065` `LATE-REPLY` 同上；`run20.b25.A.log` `proj-1a28d5ae4ca-2` `11742` ms `PONG-C25A`、`runs.bot ["done",1,…]`（1 次 dispatch，与「attempt 1」相符）、`ASSERTIONS all passed` / `EXIT 0`（11.74 s 换算一致）。「未实测」标注诚实：`VERIFICATION.md:1657-1658` 与 `rust/README.md:1171-1173` 都写明真站未触发停滞补发、新诊断分支只有源码断言 + 对照实验。

### 低（新发现，均不阻塞）

1. **对照实验 M2 的行号对不上现源码** — `VERIFICATION.md:1645` 与 `rust/README.md:1167-1169` 都写 M2 失败在 `:1596`，但 `src.contains(concat!("if bubbles.ok {", …))` 这条断言现在在 `bot_cmds.rs:1600`（`:1596` 是 `；补拍新增` 那条）。M1 `:1579`、M3 `:1578` 与源码一致。对照实验本身可复现（压回单句后 `:1600` / `:1601` 都会红），只是引用了编辑中途的旧行号。
2. **`!contains("resends = REPLY_STALL_MAX_RESENDS;")` 是整文件负向子串** — 只查「旧写法不在」，将来注释里引用这句旧代码（例如写「不再有 `resends = REPLY_STALL_MAX_RESENDS;`」）就会误红。语义侧有 `:1579` 实参断言与 `:1563` 的 `stall_resend_due(1, …) == false` 兜着，够用，但这条断言本身脆。
3. **`i_ok_arm < i_other < i_stall` 只有单边界** — 只保证补发块在 `other` 臂之后，不保证它还在 `other` 臂内：整块挪到 `match` 之后、`loop` 尾仍全绿（那时每个 tick 都过闸，`saw_streaming` 闸还在所以流式期不补发，但会和 `REPLY_TICKS_PER_POLL` 的 `continue` 错位）。`i_ok_arm < i_other` 本身是 match 臂序的恒真项。
4. **`stall_at` 重设成了双分支死赋值 + helper 形参名残留** — 闸永不重开，`:872` 的 `stall_at = now + 30s` 两条路径都读不到；`stall_resend_due(resends, …)`（`:699`）的形参名与 `:695` 的注释「no resend left」语义已从「剩余发数」变成「尝试次数」，可读性残留。
5. **双失败时补拍的 err 被丢弃，输出端无从得知补拍也失败** — `absorb_late_bubbles`（`:667-670`）在 `base.err.is_some()` 时保留先到的 pre-send err、丢掉 late err；于是「发送前失败 + 补拍也失败」只打 `；气泡快照失败：{e_pre}`，`；补拍失败` 只在发送前快照成功时出现。`:882-884` 的注释承认了这个优先级，但 `VERIFICATION.md:1638` / `rust/README.md:1162-1165` 把「补拍失败」写成通用输出，没写这半边。
6. **build 25 的 `49.24 s` / PID `21772` / CDP `55811` 在 `verify-shell/` 无留档** — 目录里只有 `run20.b25.A.log` / `run21.b25.out` / `run24.b25.700.log`，与前几轮 PID/CDP 同一惯例（控制台数字），仅提示。

### 其它核查结果（相符，无问题）

- `cargo test --manifest-path rust/Cargo.toml -p musedesk-desktop --offline` 实测 **15 passed**（0 failed，含 `cold_start_wait_and_stall_resend_are_wired_into_the_turn`）；编译无源码警告（只有 `~/.cargo/config` 弃用提示）。
- `git diff --check` 无输出（exit 0）；行尾：`bot_cmds.rs` CR=0 / LF=1605，`REVIEW.md` CR=0，`VERIFICATION.md` 1692/1692、`rust/README.md` 1311/1311（纯 CRLF）；工作区只有 `REVIEW.md` / `VERIFICATION.md` / `rust/README.md` / `rust/apps/desktop/src/bot_cmds.rs` 四个文件被改。
- 实参断言 `:1579` 与 `:1580-1581`（`is_muse_host(&account.url),` / `saw_streaming,` / `candidate.is_empty(),` / `tokio::time::Instant::now() >= stall_at,`）与源码 `:858-864` 逐字符一致（各命中 1 次）；`:1585-1586` 两个 `+= 1;` 各命中 1 次（在 `:868` / `:870`）。
- `bubble_snapshot_is_retried_once_and_reported_on_timeout`（`:1366`）仍查 `气泡快照失败：{e}`，由 else 分支满足，未因拆名失效；`absorb_late_bubbles` 未改，`late_stamp_pass_merges_keys_and_recovers_a_failed_snapshot` 仍绿。
- `snapshot_needs_retry`（`:604-606`）为 `!(b.ok && b.count > 0)`，与 `REPLY_EMPTY_SNAPSHOT_MS` 注释（`:282-286`）的新措辞一致；`REPLY_EMPTY_SNAPSHOT_MS` 循环 `:751-758` 在 `!snapshot_needs_retry` 时 break，与注释「失败也重拍」相符。
- rev36 四条低逐条落实：低 1 → `:904-909` 两句各自非零才打；低 2 → `:1587` + `:858-859` 实参断言；低 3 → `:885-890` 按 `bubbles.ok` 拆名；低 4 → `:1578` 位置断言。

### 主线程处理（rev37 之后，commit 前）

rev37 判 PASS（高 0 / 中 0 / 低 6）。六条低都不改代码，入档为下一轮候选（PASS 后不再起构建，免得改了源码又要复审）：

- **低 1（M2 对照实验行号过期：文档写 `:1596`，`if bubbles.ok {` 断言现在在 `:1600`）** — 不改，入档：下一轮顺手把两处 `:1596` 改成 `:1600`（或干脆不写行号，只写断言文本）。
- **低 2（`!src.contains("resends = REPLY_STALL_MAX_RESENDS;")` 是对全文件做负向子串检查，以后注释引用旧代码会误报）** — 不改，入档：下一轮换成更窄的断言（例如断言 `stall_resend_due(` 的实参是 `resend_ok + resend_failed,`，语义侧已有 `:1579` 与纯函数断言兜底）。
- **低 3（`i_ok_arm < i_other < i_stall` 只设单侧边界，挪到 `match` 之后仍全绿；`i_ok_arm < i_other` 是恒真项）** — 不改，入档：下一轮补上界（断言补发块在 `other` 臂的闭合 `}\n            }\n        }` 之前，或断言 `other` 臂末尾 `candidate = current;` 之后到 `if stall_resend_due(` 之间只剩 `stable = 0; }` 之类的固定尾巴），并去掉恒真项。
- **低 4（`stall_at` 重设是两分支都失效的死赋值；helper 形参名 `resends` 与注释「no resend left」已从「剩余发数」变成「尝试次数」）** — 不改，入档：下一轮删掉 `stall_at = …` 那行、把形参改名 `attempts: u32`、注释改成 `attempts < REPLY_STALL_MAX_RESENDS`。
- **低 5（发送前快照失败 + 补拍也失败时，`absorb_late_bubbles` 在 `base.err.is_some()` 时丢掉 late err，只打 `气泡快照失败：{e_pre}`）** — 不改，入档：文档里「`；补拍失败：{e}`」只在发送前快照成功时出现，下一轮要么在文档写明这半边，要么让 `absorb_late_bubbles` 把两条 err 拼起来（会动单测 `late_stamp_pass_merges_keys_and_recovers_a_failed_snapshot`）。
- **低 6（build 25 的 49.24 s / PID 21772 / CDP 55811 在 `verify-shell/` 无留档，只有三份 run 日志）** — 不改，入档：与前几轮惯例一致（构建时间/PID 只在控制台）。

本轮不改源码 / 不重编：rev37 核实的构建仍是第 25 次构建（49.24 s，PID 21772，CDP 55811，`musedesk-desktop` 15 passed，mock `run21` 6188 ms / `run24 late=700` 7065 ms，真站 `run20` muse-A `proj-1a28d5ae4ca-2` 11742 ms attempt 1 `PONG-C25A`）。行尾：`REVIEW.md`、`bot_cmds.rs` 纯 LF；`VERIFICATION.md`、`rust/README.md` 纯 CRLF；`git diff --check` 无输出。


## § rev38

结论：**PASS**（高 0 / 中 0 / 低 5）。rev37 六条低逐条核对：1 / 2 / 4 / 5 已落实，3 只补了上界（恒真项未删，文档却写「换成 / replaced」），6 按惯例保留；本轮改动本身未引入高 / 中。

### 逐条核对

- **语义：删 `stall_at` 重设后「失败 / 成功后不再补发」— 仍成立**。闸是 `attempts < REPLY_STALL_MAX_RESENDS`（`bot_cmds.rs:711`，MAX=1 `:298`），调用点喂 `resend_ok + resend_failed`（`:864-870`）；两个计数器只在 `if stall_resend_due(...)` 块内各 +1（`:873-877`），而该块开闸要求和为 0，所以和 ∈ {0,1}、u32 无溢出，任一分支 +1 后 helper 恒 false。`stall_at` 全文件仅声明一处（`:807` `let stall_at`），其余引用只有 `:869` 的 `>= stall_at` 与 `:878` 的注释，无第二个赋值点；`past_stall` 一旦为真不回退，不重设也无影响。编译无 `unused_mut` 警告（`cargo test` 实测）。
- **语义：`absorb_late_bubbles` 双失败拼接 — 自洽**。`if let Some(e) = late.err { base.err = Some(match base.err.take() { Some(pre) => format!("{pre}；补拍：{e}"), None => e }); }`（`:666-675`）：前置 ok（`base.err == None`）+ 补拍失败 → `Some(e)`（原行为，base2 仍绿）；前置失败 + 补拍失败 → `Some("{pre}；补拍：{late}")`（base4）；前置失败 + 补拍成功 → 走 `:677-678` 清 `err` 并置 `ok`（原行为，base3 仍绿）；`late.err == None` 时不动 `base.err`，与旧 `if base.err.is_none() { base.err = late.err; }` 等价。`Some("")` 不会出现：`late.err` 只来自 `stamp_bubbles_tries` 的 `format!("snapshot returned …")` 或 `eval_value` 的 `Err`，后者四个出口全是非空定串 / `format!`（`theater_cmds.rs:52-76`）。输出端 `!bubbles.ok` 走 `；气泡快照失败：{e}`（`:896`），所以双失败消息是 `气泡快照失败：{pre}；补拍：{late}`，且不配「发送前气泡 N 个」，与 `VERIFICATION.md:1668` 一致。
- **测试 — 新断言能挡回退、needle 唯一**。helper 表达式断言（`:1597`）在文件里命中 1 次；上界 needle `candidate = current;\n…stable = 0;\n}\nif stall_resend_` 命中 1 次，`stable = 0;` 另两处（`:824` 流式臂、`:853` stale 分支）都不满足尾巴，不会误命中；补发块整段结构 needle 命中 1 次。`src.matches("stall_at = ")` 实测 = 1，只命中 `:807`：`>= stall_at` 无 `=`，注释是 `stall_at reset`，测试自身用 `concat!("stall_at", " = ")` 拆开不自匹配。`i_inject < i_stall` / `i_ok_arm < i_other < i_stall` 仍在（`:1606-1607`）。
- **文档 — 数字与留档一致**：`run21.b26.out` `elapsedMs 6213` / `ASSERTIONS all passed` / `EXIT 0`；`run24.b26.700.log` `6968` `LATE-REPLY` 同上；`run20.b26.A.log` `proj-1a28d6775ee-2` `elapsedMs 12742` `PONG-C26A`、`runs.bot ["done",1,…]`（1 次 dispatch，与 attempt 1 相符）、`ASSERTIONS all passed` / `EXIT 0`（12.74 s 换算一致）。`VERIFICATION.md:1644-1646` 三处行号已改成断言文本并注明漂移；M1 `:1579`、M3 `:1578` 与 `git show HEAD` 对得上。`cargo test -p musedesk-desktop --offline` 实测 **15 passed**；`node rust/scripts/extract_fences_smoke.mjs` 实测 **26 passed, 0 failed**。N2 / N3 对照实验推演成立（N2 挪到 `match` 之后旧 `i_other < i_stall` 仍过、只有新上界红；N3 退回旧分支 base4 左 `Some("pre-boom")` 右 `Some("pre-boom；补拍：late-boom")`）。build 26 的 35.24 s → 30.66 s 重编合理（仅桌面 crate 小改动 + 重链；`let mut stall_at` 未改会触发 `unused_mut`，去掉后无警告，与本轮 `cargo test` 编译无警告一致）。

### 低（新发现，均不阻塞）

1. **恒真项 `i_ok_arm < i_other` 未删，文档却写「换成 / replaced」** — `bot_cmds.rs:1607` 仍是 `assert!(i_ok_arm < i_other && i_other < i_stall, …)`（`i_ok_arm < i_other` 由 match 臂序 / 编译器兜底，恒真）。rev37 低 3 的方向与 `VERIFICATION.md:1662` 都写「去恒真项」，`VERIFICATION.md:1646` 写「该断言 P8.21 已换成上界断言」、`rust/README.md:1170-1171` 写「P8.21 replaced the last one」、`:1181-1182` 写「instead of the trivially-true arm order」，实际是**新增**上界断言、旧断言原样保留。功能无影响，只是文档与源码不符。
2. **N1 对照实验在最终源码上不能按字面复现** — `stall_at` 已是不可变 `let stall_at`（`bot_cmds.rs:807`），照 `VERIFICATION.md:1673`「把 `stall_at = now + 30 s;` 死赋值加回补发块」会先撞 `E0384`（cannot assign twice to immutable variable）编译失败，而不是 `cold_start…` 的 `src.contains(…)` 断言失败；须同时恢复 `let mut stall_at`（或注明该实验是在去掉 `mut` 之前跑的）。
3. **M2 行号仍自相矛盾** — `VERIFICATION.md:1645` 写「当时行号 :1596，rev37 低 1 指出 `if bubbles.ok {` 断言实为 :1600」；`git show HEAD:rust/apps/desktop/src/bot_cmds.rs | grep -n` 显示该断言在 HEAD 就是 `:1600`（`:1596` 是别的断言），「当时行号 :1596」本身是误记，建议改成「原文误记 :1596，实为 :1600」。
4. **`matches("stall_at = ").count() == 1` 仍是全文件子串计数，且结构断言把注释钉进测试** — `bot_cmds.rs:1630` 若以后注释 / 文档字符串里出现 `stall_at = ` 会误红（与 rev37 低 2 同类，范围更窄）；`:1621-1629` 的块断言末尾依赖注释 `// no stall_at reset`（`:878`），改写注释也会红。语义侧有 `:1590-1595` 纯函数断言 + `:1597` helper 表达式 + `:1616` 实参断言兜底，够用。
5. **build 26 的 `35.24 s` / `30.66 s` / PID `5084` / CDP `49650` 在 `verify-shell/` 无留档** — 目录里只有 `run20.b26.A.log` / `run21.b26.out` / `run24.b26.700.log`，与 rev37 低 6 同一惯例（控制台数字），仅提示。

### 其它核查结果（相符，无问题）

- `cargo test --manifest-path rust/Cargo.toml -p musedesk-desktop --offline` 实测 **15 passed**（0 failed，含 `cold_start_wait_and_stall_resend_are_wired_into_the_turn`、`late_stamp_pass_merges_keys_and_recovers_a_failed_snapshot`）；无源码警告（只有 `~/.cargo/config` 弃用提示）。
- `node rust/scripts/extract_fences_smoke.mjs` 实测 **26 passed, 0 failed, 26 total**，exit 0。
- `git diff --check` 无输出（exit 0）；行尾：`bot_cmds.rs` CR=0 / LF=1650（纯 LF），`REVIEW.md` CR=0，`VERIFICATION.md` 1721/1721、`rust/README.md` 1333/1333（纯 CRLF）；工作区只有 `VERIFICATION.md` / `rust/README.md` / `rust/apps/desktop/src/bot_cmds.rs` 三个文件被改（`REVIEW.md` 为本轮追加）。
- rev37 六条低逐条落实：低 1 → 行号改断言文本（`VERIFICATION.md:1644-1646`、`rust/README.md:1169-1171`，残留见低 3）；低 2 → `!contains("resends = …")` 已删（全文件 `resends` 只剩 3 处测试文案 / 注释），换成块结构 + `matches` 计数（残留见低 4）；低 3 → 上界断言已加（残留见低 1）；低 4 → `attempts` 改名 + 死赋值删除 + `let stall_at`（`:700-712`、`:807`、`:878-879`）；低 5 → `absorb_late_bubbles` 拼接 + base4（`:666-675`、`:1513-1532`）；低 6 → 惯例不变（见低 5）。

### 主线程处理（rev38 之后，commit 前）

rev38 判 PASS（高 0 / 中 0 / 低 5）。只改了文档（不动源码、不重编），逐条：

- **低 1（文档说「换成上界」但 `i_ok_arm < i_other && i_other < i_stall` 还在，`VERIFICATION` / README 写成 replaced）— 已改文档**：`VERIFICATION.md` 第二十三轮段改成「新增位置上界断言；旧的手臂顺序断言仍保留，rev38 低 1 指出恒真、本轮没删」，`rust/README.md` 的 Twenty-third pass 段与 `### Next (P7+)` 段同步改成「also pins … the arm-order assertion stays … replaces the global negative assertion with positive block checks」。恒真断言本身留到下一轮删。
- **低 2（N1 对照实验在最终源码上会先 `E0384`）— 已改文档**：`VERIFICATION.md` N1 条注明该实验是在 `let mut stall_at` 还在时做的，在最终源码上要同时加回 `mut` 才会走到断言失败。
- **低 3（M2 行号自相矛盾：写「当时 :1596」又写「实为 :1600」）— 已改文档**：改成「当时记的行号 :1596 不准：HEAD 上 `if bubbles.ok {` 断言在 :1600，rev37 低 1 指出」。
- **低 4（`matches("stall_at = ")` 仍是全文件子串计数、结构断言把注释 `// no stall_at reset` 钉进测试）— 不改，入档**：与 rev37 低 2 同类、范围更窄；下一轮把结构断言截到注释前（只钉 `resend_failed += 1;
                    }
`），`stall_at = ` 计数换成「补发块内没有 `stall_at =`」的局部检查。
- **低 5（build 26 的 35.24 s / 30.66 s / PID 5084 / CDP 49650 在 `verify-shell/` 无留档）— 不改，入档**：与 rev37 低 6 同一惯例（构建时间/PID 只在控制台）。

本轮未改源码 / 未重编：rev38 核实的构建仍是第 26 次构建（35.24 s + 去 `mut` 后 30.66 s 重编、无警告，PID 5084，CDP 49650，`musedesk-desktop` 15 passed，smoke 26/26，mock `run21` / `run24 late=700` 绿，真站 `run20` muse-A `proj-1a28d6775ee-2` 12742 ms attempt 1 `PONG-C26A`）。行尾：`REVIEW.md`、`bot_cmds.rs` 纯 LF；`VERIFICATION.md`、`rust/README.md` 纯 CRLF；`git diff --check` 无输出。

## § rev39

结论：**PASS**（高 0 / 中 0 / 低 4）。rev38 低 1 / 低 4 已收口（恒真项删除、块断言截到注释前、`stall_at = ` 改局部检查），低 5 的留档惯例也补上（`verify-shell/builds.log` 记 build 25–27）；生产代码零改动；4 条对照实验我在最终源码上逐条重跑，C1/C2/C4 红、C3 绿，行号与文案与文档一致；无高 / 中。

### 逐条核对

- **rev38 低 1（删恒真断言）— 已收口**。`bot_cmds.rs:1607` 现为 `assert!(i_other < i_stall, "the stall resend must run after the other arm")`，`i_ok_arm < i_other` 项已删；`i_ok_arm` 仍被 `:1638` `let i_stream = i_ok_arm;` 使用（无 unused 警告，实测 `cargo test` 无 rustc 警告）。文档同步：`VERIFICATION.md:1695`、`rust/README.md:1194-1195` 均写「去掉 `i_ok_arm < i_other`、只留 `i_other < i_stall`」，与源码一致。`i_inject < i_stall`（`:1606`）保留。
- **rev38 低 4（块断言钉注释 + 全文件 `stall_at = ` 计数）— 已收口**。needle（`:1620-1627`）现在止于 `resend_failed += 1;\n                    }\n`，不再含 `// no stall_at reset`，并带失败文案 `the resend block counts a success and a failure apart`；全文件命中数 1。C3（把注释改成 `// the stall clock is left untouched: one attempt is the whole budget`）我实跑 → `1 passed`（断言确实不再钉注释）。局部检查 `resend_block = &src[i_stall..i_tail]`（`:1630-1636`）：`i_stall=38005`（`if stall_resend_due(`，全文件命中 1）、`i_tail=38876`（`if candidate.is_empty() {\n        let mut suffix = String::new();`，全文件命中 1），`i_stall < i_tail` 成立，切片 871 字节覆盖 `:864-883`（补发块整段 + `other` 臂 / `match` / `loop` 的收尾花括号），块内含 `resend_failed += 1;`、不含 `stall_at = `（块内只有 `>= stall_at,`）。`stall_at = ` 全文件仍只有 `:807` 的声明一处（字节 35162，在 `i_stall` 之前，不进切片）。
- **对照实验我逐条重跑（最终源码，跑完恢复，sha256 与 `verify-shell/bot_cmds.p8.22.bak` 一致 `7499a46f…`）**：C1（块内加 `stall_at = tokio::time::Instant::now();` + `let mut stall_at`）→ FAILED `bot_cmds.rs:1637: the resend block must not reassign stall_at`；C2（整块挪到 `other` 臂外、`match` 之后）→ FAILED `bot_cmds.rs:1609: the resend block must close the other arm's if/else chain`；C3 → 1 passed；C4（`resend_failed += 1;` → `+= 2;`）→ FAILED `bot_cmds.rs:1620: the resend block counts a success and a failure apart`。行号 / 文案与 `VERIFICATION.md:1702-1705` 完全一致。
- **文档数字与留档**：`verify-shell/builds.log` 三行 build 25/26/27 与 `VERIFICATION.md:1651/1680/1710`、`rust/README.md:1188-1190/1205-1208` 对得上；build 25/26 行我也拿 `run20.b25.A.log` / `run21.b25.out` / `run24.b25.700.log` / `run20.b26.A.log` / `run21.b26.out` / `run24.b26.700.log` 逐条核过（11742 `PONG-C25A` / 6188 / 7065；12742 `PONG-C26A` / 6213 / 6968）全符。build 27：`run21.b27.out` elapsedMs 6195、`run24.b27.700.log` 7149、`run20.b27.A.log` `proj-1a28d74f1ea-2` 12745 ms `PONG-C27A` `runs.bot ["done",1,…]`（1 次 dispatch = attempt 1）、三份都 `ASSERTIONS all passed` / `EXIT 0`，与 `VERIFICATION.md:1710-1712`、`rust/README.md:1205-1208`、`VERIFICATION.md:1691` 缺口长行一致（12745 → 12.74 s 沿用前几轮的截断记法）。
- **文档引用行号**：`:1607`（`i_other < i_stall`）、`:1615`（上界断言的文案行，断言 1609-1615）、`:1620-1627`（块结构断言）、`:1635`（`resend_failed += 1;` 非空检查）、`:1636`（`!contains("stall_at = ")`）逐一核对，全对。段位：`### 第二十四轮（P8.22）` 在 `### 未验证 / 已知缺口（真壳后）` 之前（`VERIFICATION.md:1689`，无重复段）；`rust/README.md` 的 `Twenty-fourth pass` 在 `Launch note` 之前、`### Next (P7+)` 段尾追加，位置正确。缺口长行 `…第二十三轮（P8.21）…；第二十四轮（P8.22）…` 衔接完整（`）；仍缺：` 未被截断）。
- **生产代码零改动**：`git diff` 的 `bot_cmds.rs` 三个 hunk 全在 `mod tests` 的 `cold_start_wait_and_stall_resend_are_wired_into_the_turn` 内（`@@ -1604` 起，13 增 7 删）；`stall_resend_due`（`:704-712`）与调用点（`:864-880`）逐行未变。

### 低（新发现，均不阻塞）

1. **C2 的归类措辞错位** — `VERIFICATION.md:1703` 写「C2（截短后的结构断言仍挡搬迁）」、`rust/README.md:1202-1203` 写「still fails the truncated upper-bound assertion」；实跑 C2 红在 `:1609` 的 `the resend block must close the other arm's if/else chain`，拦下的是 P8.21 新增、本轮未动的**上界断言**（`:1609-1615`），被截短的块结构断言（`:1620-1627`）在搬迁后仍绿。结论（C2 红）与引用文案 / 行号都对，只是把拦截者叫错了。
2. **`i_other < i_stall` 与上界断言语义重叠（非恒真，未回到恒真）** — 上界 needle 唯一命中且位于 `other => {` 之后，上界断言绿时它必绿；只有当 `other` 臂之前再出现一个 `if stall_resend_due(` 时它才有独立价值。保留无害、可读，但和 rev38 低 1 同源：删掉严格恒真项后，还留着一条几乎总被上界蕴含的位置断言。
3. **局部 `stall_at = ` 检查的覆盖收窄 + 依赖单空格** — 切片 `[i_stall..i_tail]` 只覆盖 `:864-883`：块之前（`Ok(true)` 臂、if/else 链内）或 `i_tail` 之后的 `stall_at = ` 赋值逃检，旧的全文件 `count() == 1` 会抓；缓解是 `let stall_at` 不可变（须先恢复 `mut` 才过编，C1 已证）。另外 `!contains("stall_at = ")` 依赖一个空格，`stall_at=tokio::…` / 多空格写法漏检。
4. **`VERIFICATION.md:1698` 的 `git diff --stat` 说法不准** — 写「`git diff --stat` 只有 `rust/apps/desktop/src/bot_cmds.rs`，13 增 7 删」；整仓 `git diff --stat` 实际列 3 个文件（`bot_cmds.rs` 13/7、`VERIFICATION.md` 32/1、`rust/README.md` 21/0）。13/7 与「生产代码零改动」都对，缺 `-- rust/` 限定或「rust 侧」二字。

### 其它核查结果（相符，无问题）

- `cargo test --manifest-path rust/Cargo.toml -p musedesk-desktop --offline` 实测 **15 passed**（0 failed），无 rustc 源码警告（只有 `~/.cargo/config` 弃用提示）。
- `node rust/scripts/extract_fences_smoke.mjs` 实测 **26 passed, 0 failed, 26 total**，exit 0。
- `git diff --check` 无输出（exit 0）；行尾：`bot_cmds.rs` CR=0 / LF=1656（纯 LF）、`REVIEW.md` CR=0（纯 LF）、`VERIFICATION.md` 1752/1752、`rust/README.md` 1356/1356（纯 CRLF，无裸 LF / 裸 CR）；工作区被改的只有 `VERIFICATION.md` / `rust/README.md` / `rust/apps/desktop/src/bot_cmds.rs` 三个文件。
- 关键 needle 全文件命中数：`if inject_message(&win, &prompt, true).await {` 1、`other => {\n                if let Err(e) = other {` 1、`if stall_resend_due(` 1、`Ok(true) => {\n                // Still writing` 1、`i_tail` needle 1、块结构 needle 1、上界 needle 1、helper 表达式 1、`saw_streaming = true;` 1、`need_stable = REPLY_STABLE_POLLS + 1;` 1。
- `git show HEAD` 的上一版对照：`bot_cmds.rs` 本轮只删了 `i_ok_arm < i_other &&`、把 needle 末尾注释去掉、把 `matches("stall_at = ").count() == 1` 换成局部两条；其余断言原样未动。
- 全文件 `stall_at` 引用：声明 `:807`（`let stall_at`）、补发实参 `:869`（`>= stall_at`）、注释 `:878`（`no stall_at reset`），无第二处赋值；`resend_ok` / `resend_failed` 只在 `:874` / `:876` 各 +1，预算 `REPLY_STALL_MAX_RESENDS = 1` 语义未变。

### 主线程处理（rev39 之后，commit 前）

rev39 判 PASS（高 0 / 中 0 / 低 4）。只改文档两处（不动源码、不重编），逐条：

- **低 1（C2 归类措辞错位：拦下搬迁的是 P8.21 的上界断言，不是本轮截短的块结构断言）— 已改文档**：`VERIFICATION.md` 第二十四轮段 C2 标题改成「C2（上界断言仍挡搬迁；本轮截短的块结构断言只管计数分支，搬迁后它仍绿）」；`rust/README.md` Twenty-fourth pass 段改成 "C2 moving the block out of the `other` arm still fails the upper-bound assertion (not the truncated block assertion, which only guards the counters)"。
- **低 2（`i_other < i_stall` 与上界断言语义重叠，非恒真）— 不改，入档**：保留作可读性位置断言（上界断言绿时它必绿，只有 `other` 臂之前再出现第二个 `if stall_resend_due(` 时才有独立价值）；下一轮若再动这段测试可顺手删掉。
- **低 3（局部 `stall_at = ` 检查覆盖收窄到 `[i_stall..i_tail]` 且依赖单空格）— 不改，入档**：缓解是 `let stall_at` 不可变（须先恢复 `mut` 才过编，C1 已证）；下一轮若要更强可改成「`stall_at` 的引用只有声明与 `>= stall_at` 两处」的计数断言，或按 token 而非单空格匹配。
- **低 4（`VERIFICATION.md:1698` 写「`git diff --stat` 只有 `bot_cmds.rs`」不准）— 已改文档**：改成「`git diff --stat -- rust/` 只有 `rust/apps/desktop/src/bot_cmds.rs`，13 增 7 删，全在测试函数内（整仓 stat 另列 `VERIFICATION.md` 与 `rust/README.md` 两份文档，不含生产代码）」。

本轮未改源码 / 未重编：rev39 核实的构建仍是第 27 次构建（28.68 s、墙钟 28.99 s、无警告，PID 25476，CDP 56191，`musedesk-desktop` 15 passed，smoke 26/26，mock `run21` 6195 ms / `run24 late=700` 7149 ms，真站 `run20` muse-A `proj-1a28d74f1ea-2` 12745 ms attempt 1 `PONG-C27A`，`verify-shell/builds.log` 留档 build 25–27）。行尾：`REVIEW.md`、`bot_cmds.rs` 纯 LF；`VERIFICATION.md`、`rust/README.md` 纯 CRLF；`git diff --check` 无输出。

## § rev40

结论：**PASS**（高 0 / 中 0 / 低 4）。rev39 低 2 / 低 3 已收口：`i_other` 变量与 `i_other < i_stall` 断言删除后，上界断言（`:1608-1614`）仍唯一钉住补发块紧跟 `other` 臂 if/else 链；`stall_at` 检查改为「声明之后到超时分支之前」去整行 `//` 注释 + 去全部空白的扫描（`:1635-1646`），无空格 / 多空格 / `Ok(true)` 臂赋值都能拦下，整行注释提及不误报。生产代码零改动；实测 `cargo test` 15 passed、smoke 26 passed、`git diff --check` 干净、行尾符合；文档数字 / 行号 / 留档逐条对得上；无高 / 中。

### 逐条核对

- **rev39 低 2（删与上界断言重叠的 `i_other < i_stall`）— 已收口**。`bot_cmds.rs:1602-1605` 只剩 `i_inject < i_stall`，`let i_other` 与 `assert!(i_other < i_stall, …)` 均已删（全文不再有 `i_other`）；上界 needle（`:1608-1614`，`candidate = current;\n…}\n                if stall_resend_`）全文件命中 1，位置 37851，位于 `other => {`（`:829`）之后、`if stall_resend_due(`（`:864`，命中 1）之前，因此 `i_stall` 必在 `other` 臂内，删掉的断言确实被上界蕴含，无鉴别力损失。搬迁对照 D4（块移到 `match` 之后）在我按测试同款字节切片的模拟里 `upper=False`，仍红在 `:1608` 文案 `the resend block must close the other arm's if/else chain`。
- **rev39 低 3（`stall_at` 局部单空格检查覆盖收窄）— 已收口**。`:1635-1646`：`decl = concat!("stall_at", " = ")`、`i_decl = src.find(decl).unwrap()`、`assert!(i_decl < i_stall && i_stall < i_tail)`、`after_decl = &src[i_decl + decl.len()..i_tail]`、`code_only` 丢整行 `//`、`assert!(code_only.contains("stall_at"))`、`compact` 去空白后 `assert!(!compact.contains(concat!("stall_at", "=")))`。实跑当前源码：`i_decl=35162`（`:807` 声明，`decl` 全文件 2 命中，见低 1）、`i_stall=38005`（`:864`）、`i_tail=38876`（`:884`），切片 3703 字节，边界均为 ASCII（`i_decl+11` 落在 ` = ` 之后、`i_tail` 在 `    if candidate...` 行首），含中文注释也不破 UTF-8 边界（模拟切片可正常 decode）。旧 `let resend_block` 与两条断言已删，无 unused 警告。
- **对照实验（不落盘改源码，用 Python 按测试同款字节 `find` / `lines` / `trim_start` / `join` / 去 `is_whitespace` 逻辑在内存副本上复算）**：BASE 绿（`upper=True`、`i_decl<i_stall<i_tail`、`code_only` 含 `stall_at`、`compact` 不含 `stall_at=`）；D1（`let mut stall_at` + 补发块内 `stall_at=tokio::time::Instant::now();`）→ `compact` 命中 `stall_at=`（断言 `:1646`，加一行后 `:1647`），红；D2（`stall_at   = …`）→ 同红；D3（`Ok(true)` 臂 `saw_streaming = true;` 后赋值）→ 同红（旧局部切片确实会漏）；D4 → 上界断言红（`:1608`）；D5（`Ok(true)` 臂整行注释 `// stall_at = never assigned here`）→ `code_only` 丢行后绿。逻辑与主线程所述一致。
- **文档数字与留档**：`verify-shell/builds.log` build 28 行（`58.67 s (wall 59.13)`、PID 27332、CDP 59578、`run21.b28.out 6211 ms`、`run24.b28.700.log 7050 ms`、`run20.b28.A.log proj-1a28d866967-2 31690 ms PONG-C28A`）与 `VERIFICATION.md:1743-1749`、`rust/README.md:1222-1225`、`VERIFICATION.md:1755` 缺口长行（31.69 s、`PONG-C28A`）一致。我逐份读了 `run21.b28.out`（elapsedMs 6211、`ASSERTIONS all passed` / `EXIT 0`）、`run24.b28.700.log`（7050、`LATE-REPLY`、`ASSERTIONS all passed` / `EXIT 0`）、`run20.b28.A.log`（31690、`PONG-C28A`、bot `["done",1,…]` 即 1 次 dispatch = attempt 1、`ASSERTIONS all passed` / `EXIT 0`）。
- **文档引用行号**：`:1608-1614`（上界断言）、`:1631-1646`（`stall_at` 检查段）、`:1635-1636`（`decl` / `i_decl`）、`:1637`（位置断言）、`:1638`（`after_decl`）、`:1639-1643`（`code_only`）、`:1644`（`code_only.contains`）、`:1645-1646`（`compact` + 断言）逐一对照当前源码全对；`VERIFICATION.md:1720` 第二十五轮段在 `:1753`「未验证 / 已知缺口」之前，`rust/README.md:1211` `Twenty-fifth pass` 在 `:1227` `Launch note` 之前、`:1307` 段尾追加，位置正确；缺口长行 `…；第二十五轮（P8.23）…` 衔接完整。
- **生产代码零改动**：`git diff` 的 `bot_cmds.rs` 两个 hunk（`@@ -1600,12 +1600,11 @@`、`@@ -1625,15 +1624,26 @@`）全在 `mod tests` 的 `cold_start_wait_and_stall_resend_are_wired_into_the_turn`（`:1583-1664`）内，numstat 18 增 8 删，与文档「18 增 8 删」一致；`stall_resend_due`（`:704-712`）与调用点（`:864-880`）未动。

### 低（新发现，均不阻塞）

1. **`decl = "stall_at = "` 全文件 2 命中，`i_decl` 依赖 `find` 顺序** — 命中在 `:807` 声明与本轮新注释 `:1629`（`stall_at = x`）。当前声明在前所以 `i_decl` 正确；若将来在 `:807` 之前加一条含 `stall_at = ` 的注释，`i_decl` 会指向注释，切片会把真正的 `let stall_at = …` 包进来，`compact` 命中 `stall_at=` 直接误红（方向安全、会响，但文案会指向错误的赋值）。文档未提这个 2 命中。
2. **名字与 `=` 之间插块注释可绕过 `compact`** — 模拟 D6：`let mut stall_at` + `stall_at /* x */ = tokio::time::Instant::now();` → `compact` 为 `stall_at/*x*/=…`，不含 `stall_at=`，仍绿。需先恢复 `mut` 才过编，属理论盲区；去注释再压缩或按 token 匹配可关。
3. **`i_tail` 之后（`:884+`）仍不扫** — 文档「未改 / 仍缺」已披露；那里是超时分支与函数尾，`let mut` 时可塞赋值逃检，当前无实际影响，属已接受的残留。
4. **`assert!(code_only.contains("stall_at"))` 独立鉴别力弱** — 在 `i_decl < i_stall < i_tail` 且 `:1617` 的 `>= stall_at,` needle 唯一位于切片内的前提下几乎必真，只能防切片取空 / 用点被挪到 `i_tail` 之后；作非空 sanity 可以，别当覆盖证据（文档 `:1731` 的定位「切片真的够到用点、非空」措辞还算克制）。

### 其它核查结果（相符，无问题）

- `cargo test --manifest-path rust/Cargo.toml -p musedesk-desktop --offline` 实测 **15 passed**（0 failed），无源码警告（只有 `~/.cargo/config` 弃用提示）。
- `node rust/scripts/extract_fences_smoke.mjs` 实测 **26 passed, 0 failed, 26 total**，exit 0。
- `git diff --check` 无输出（exit 0）；行尾：`bot_cmds.rs` CR=0 / LF=1666（纯 LF）、`REVIEW.md` 改前 CR=0 / LF=2388 且结尾恰好一个换行、`VERIFICATION.md` 1785/1785、`rust/README.md` 1378/1378（纯 CRLF，裸 LF=0、裸 CR=0）；工作区改动只有 `VERIFICATION.md` / `rust/README.md` / `rust/apps/desktop/src/bot_cmds.rs` 三个文件。
- 关键 needle 全文件命中数：`if inject_message(&win, &prompt, true).await {` 1（`i_inject` 字节 32881）、`if stall_resend_due(` 1（38005）、`Ok(true) => {
                // Still writing` 1（35550）、`i_tail` needle 1（38876）、上界 needle 1（37851）、`stall_at = ` 2（35162 与测试注释）。
- `stall_at` 全文件引用：声明 `:807`（`let stall_at`）、实参 `:869`（`>= stall_at,`）、注释 `:878`、测试 `:1617/:1629/:1630/:1635/:1644/:1646`，无第二处赋值；`resend_ok` / `resend_failed` 只在 `:874` / `:876` 各 +1，`REPLY_STALL_MAX_RESENDS = 1` 语义未变。

### 主线程处理（rev40 之后，commit 前）

rev40 判 PASS（高 0 / 中 0 / 低 4）。四条低均不改源码 / 不重编，入档为下一轮候选；只补了一行文档把其中两条写明：

- **低 1（`decl = "stall_at = "` 全文件命中 2 处：声明 `:807` + 本轮测试注释里的写法示例，`i_decl = src.find(decl)` 依赖声明排在前）** — 不改，入档：`VERIFICATION.md` 第二十五轮「未改 / 仍缺」补了一行写明；下一轮可把测试注释里的写法示例改成不含 `stall_at = ` 字面量（如写 `stall_at=` / `stall_at<sp>=`），或把锚点改成只认行首缩进的 `let stall_at = ` / `let mut stall_at = `。
- **低 2（`stall_at /* x */ = …` 在名字与 `=` 之间插块注释可绕过 `compact` 检查）** — 不改，入档：须先恢复 `let mut` 才过编，理论盲区；下一轮若要堵，可先剥掉 `/* … */` 块注释再 compact，或按 token 判定（名字后第一个非空白非注释字符是否 `=`）。
- **低 3（`i_tail` 之后仍不扫描）** — 不改：`VERIFICATION.md` 第二十五轮「未改 / 仍缺」已披露（那里只有超时分支与函数尾，且 `let stall_at` 不可变才过编）。
- **低 4（`assert!(code_only.contains("stall_at"))` 独立鉴别力弱）** — 不改，入档：只作非空 / 范围检查，真正的鉴别力在 `compact.contains("stall_at=")` 与 `i_decl < i_stall < i_tail`。

本轮未改源码 / 未重编：rev40 核实的构建仍是第 28 次构建（58.67 s、墙钟 59.13 s、无警告，PID 27332，CDP 59578，`musedesk-desktop` 15 passed，smoke 26/26，mock `run21` 6211 ms / `run24 late=700` 7050 ms，真站 `run20` muse-A `proj-1a28d866967-2` 31690 ms attempt 1 `PONG-C28A`，`verify-shell/builds.log` 追加 build 28）。行尾：`REVIEW.md`、`bot_cmds.rs` 纯 LF；`VERIFICATION.md`、`rust/README.md` 纯 CRLF；`git diff --check` 无输出。

## § rev41

结论：**PASS**（高 0 / 中 0 / 低 6）。P8.24 的 debug-only `MUSEDESK_TEST_MUSE_HOSTS` 覆盖逻辑边界清楚、release 确实忽略、单测两条关键断言经 E1 / E2 实测有鉴别力，真壳三模式与回归留档数字逐条对得上文档；只有 6 条不阻塞的低（测试缺口、默认端口措辞、mock 打戳窗口、文档两处措辞、缺口长行收录）。

### 逐条核对

- **`git status --short`**：实测 ` M VERIFICATION.md`、` M rust/README.md`、` M rust/crates/musedesk-runtime/src/site.rs` 三个文件，与声明一致。
- **`git diff --stat -- rust/`「只有 `site.rs`」— 声明不准（低 5）**：实测两份文件——`rust/README.md`（35 行）+ `rust/crates/musedesk-runtime/src/site.rs`（`56 +…-`，整仓 89 增 2 删）；`git diff --numstat -- rust/crates/musedesk-runtime/src/site.rs` = `55 1`，文件 77 行、CR=0 / LF=77、结尾恰好一个 `\n`。「唯一源码改动」成立，stat 句本身不成立（`README.md` 就在 `rust/` 下）。
- **`site.rs` 改动内容**：逐行核对与声明一致——`is_muse_host`（`:9-15`）debug 调 `test_muse_hosts()`、release 给空 `Vec`（`:12-13`）；`test_muse_hosts`（`:48-59`）`split(',')` + `trim` + `to_ascii_lowercase` + 丢空项；`is_muse_host_with`（`:17-46`）`starts_with("http")` 门（`:18-20`）→ 真 muse 域名与子域（`:24-32`）→ authority 精确匹配（`:35-39`）→ `Err` 回落 `contains`（`:41-44`）；单测 `:66-76` 共 8 条断言（`:68/:69/:70/:71/:72/:73/:74/:75`）。
- **`cargo test -p musedesk-runtime --offline`**：实测 `1 passed` / `23 passed` / `13 passed` / `4 passed` / `26 passed` / `13 passed` / `10 passed` / doc-tests `0 passed`，全部 0 failed，与声明 1/23/13/4/26/13/10/0 一致。
- **`cargo test -p musedesk-desktop --offline`**：实测 **15 passed**（0 failed）。
- **`node rust/scripts/extract_fences_smoke.mjs`**：实测 `26 passed, 0 failed, 26 total`，exit 0。
- **`cargo check -p musedesk-runtime --release --offline`**：在 `site.rs` mtime 变化后重编（`Checking musedesk-runtime … Finished release profile … in 1.50s`），通过；`rust/Cargo.toml` 的 `[profile.release]` 只有 `opt-level = "s"` / `lto` / `strip`，没开 `debug-assertions`，所以 release 下 `#[cfg(debug_assertions)]` 为假、`test_muse_hosts()` 不参与编译，环境变量被忽略成立。
- **`git diff --check`**：无输出，exit 0（只有 git 自己的 LF→CRLF 提示，`core.autocrlf=true`、无 `.gitattributes`，属仓库既有配置）。
- **E1**：把 `:39` 改成 `false && extra.iter().any(...)`（保持行数）→ 实测 `panicked at crates\musedesk-runtime\src\site.rs:68:9: assertion failed: is_muse_host_with("http://127.0.0.1:8799/chat?tag=NOREPLY&noreply=1", &extra)`，与声明一致（文档把 `:68:9` 简写成 `:68`，可接受）。
- **E2**：改成 `entry.split(':').next() == Some(host.as_str())` + `let authority = host.clone()`（保持 5 行）→ 实测 `panicked at crates\musedesk-runtime\src\site.rs:69:9: other mock ports stay mock`，与声明一致。（我第一次补丁少写一行 filler，报错落在 `:68`；补齐行数后回到 `:69`——说明文档引用的行号对行数敏感，属正常。）
- **恢复**：从仓外备份还原，`sha256` 前后同为 `34d229b70c6654f5fc55a0354b1d8114b5acaa7a7f2d1803c5589c79a34249c4`；`cargo test -p musedesk-runtime --offline --lib site::tests` 实测 `1 passed`；`git diff --numstat` 仍 `55 1`。
- **留档 `run26.b29.first.out`**：`elapsedMs 38734`、`sends count 2`、`gaps [31218]`、两条 prompt 全文相同（脚本按全等断言通过，输出只截前 40 字）、`out = NOREPLY-REPLY`、`bot ["done",1,…]`（attempt 1）、`dispatches 3`、`events 10`、`ASSERTIONS all passed` / `EXIT 0`、`pid proj-1a28daa3129-6`、URL `?noreply=first&reply=NOREPLY-REPLY`。逐项与文档一致；`events.jsonl` 独立佐证 `1797673073076 send=1` 与 `1797673104294 send=2`（差 31218）。
- **留档 `run26.b29.timeout.out`**：`elapsedMs 483364`、`sends count 4`、`gaps [31174, 210399, 31199]`、`bot ["failed",2,"等待「mock-NOREPLY-timeout」回复超时（240s）；发送前气泡 0 个；空快照重拍 2 次；停滞补发 1 次",""]`、`dispatches 3`、`events 8`、`ASSERTIONS all passed` / `EXIT 0`。error 同时含 `回复超时（240s）` 与 `；停滞补发 1 次`、不含 `停滞补发失败` ✓。`events.jsonl` 四条（`send` 5..8，ts `1797672493512` / `1797672524686` / `1797672735085` / `1797672766284`）差值正好 31174 / 210399 / 31199。
- **留档 `run26.b29.negative.out`**：`elapsedMs 45420`、`res: null`（仍在跑）、`sends count 1`、`cancel: cancelled`、`ASSERTIONS all passed` / `EXIT 0`，URL `8798 ?tag=NEG&noreply=1`；`events.jsonl` 佐证 `NEG send=2`（账号复用，本次只 1 条新事件）✓。
- **留档回归**：`run21.b29.out` `5912 ms` ✓；`run24.b29.700.log` `8238 ms` / `LATE-REPLY` ✓；`run20.b29.A.log` `proj-1a28dab9dc4-9`、`21005 ms`、`bot ["done",1,…]`（attempt 1）、`out-1.md = PONG-C29A` ✓。
- **`builds.log` build 29 行**：`48.09 s (wall 48.32)`、`PID 28116`、`CDP 62982`、三模式与回归数字全部与文档一致 ✓。`warning-free`：本机重编 `cargo build -p musedesk-desktop --offline`（runtime + desktop 两个 crate，耗时 71 s）无任何 rustc 警告，只有 `~/.cargo/config` 弃用提示，与「warning-free」一致（耗时因负载不可比，不矛盾）。
- **行尾**：`VERIFICATION.md` CR=1825 / LF=1825（纯 CRLF）、`rust/README.md` CR=1411 / LF=1411（纯 CRLF）、`site.rs` CR=0 / LF=77、`REVIEW.md` 改前 CR=0 / LF=2428 且结尾恰好一个 `\n` —— 与声明一致。
- **文档行号**：`VERIFICATION.md:1754` 第二十六轮段 ✓、`rust/README.md:1227` Twenty-sixth pass ✓、`:1338` Next (P7+) 段尾追加 ✓；`site.rs` 全部引用行号（`:9-15` / `:12-13` / `:17-46` / `:18-20` / `:24-32` / `:35-39` / `:41-44` / `:48-59` / `:66-76` / `:68` / `:69` / `:70` / `:71-72` / `:73-74` / `:75`）逐一核对全对。
- **「补发路径在真壳上首次跑通」**：成立——真壳二进制 + 8799 mock，第一发不回、31218 ms 后自动重发同一 prompt、第二发拿到 `NOREPLY-REPLY` 完成回合；同段与「未改 / 仍缺」都写明「真实 muse.ai 仍未触发」，`rust/README.md` 也写 "The resend still has not fired on the real site."，没把 mock 说成真站，措辞不夸大。
- **脚本两个坑**：`run26_stall_resend.mjs` 实测确实 `window.__r26 = { pid, … }`（`:111-112`）+ 轮询 `j.pid === pid`（`:121`），first 模式 `fresh` 删该账号的 bot 再删号重建（`:56-67`）；`mock_muse.py` 确实 `send()` 开头 `sends += 1`、事件 JSON 带 `send`、`?noreply=1` / `?noreply=first`（`NOREPLY === 'first' && sends === 1` 只拦第一发）✓。坑 1 的串台盘面 `proj-1a28d99b4b7-2` 四条 send 在 `events.jsonl` 里差值为 31162 / 210576 / 31099，与文档一致；坑 2 措辞不准见低 4。

### 高 / 中 / 低（新发现）

高：无
中：无
低：

1. **`test_muse_hosts()` 的解析完全无单测**（`site.rs:48-59`）— `split(',')` / `trim` / `to_ascii_lowercase` / 丢空项四件事只靠读代码；`is_muse_host` 的 debug / release 分支也无测试（单测只调 `is_muse_host_with` 传字面 slice）。触发条件：将来改坏任一环（例如漏 `trim`），`MUSEDESK_TEST_MUSE_HOSTS=" 127.0.0.1:8799"` 会静默不命中、真壳不补发，而 `cargo test` 仍全绿，只能靠 run26 的 `sends.length === 4 / 2` 断言兜底。把解析拆成纯函数并加一条 `" 127.0.0.1:8799 ,, MUSE.AI "` 的断言即可。
2. **显式默认端口 URL 与文档「有端口 `host:port`，无端口裸 `host`」措辞不符**（`site.rs:35-38`）— `url::Url::port()` 对 scheme 默认端口返回 `None`（`http://HOST:80/x` → `port() == None`，`https://HOST:443` 同理），authority 退化成裸 `host`。触发条件：把 `MUSEDESK_TEST_MUSE_HOSTS` 写成 `HOST:80` 去覆盖 `http://HOST:80/` 页面 → 静默不命中；反过来写裸 `HOST` 则只命中无端口 / 默认端口 URL（显式非默认端口的 authority 仍是 `host:port`，不会误命中其他 mock 端口，方向安全）。mock 用 8799，不影响本轮验证；建议措辞改成「按 `Url::port()`（默认端口已归一）拼 authority」。
3. **覆盖把 mock 8799 一并纳入「发送后打戳」路径，200 ms 回复落进打戳窗口**（`bot_cmds.rs:772-776` 与 `site.rs:5-7` 注释）— `is_muse_host` 一真，`bot_cmds` 三处 muse 门（`:739` side chat、`:776` 发送后打戳、`:866` 停滞补发）全开；`:772` 的注释明说 mock host 跳过打戳正是为了「a 200 ms mock reply can never be stamped」。触发条件：`run26` first 模式第二发后 200 ms 回复渲染，若 `stamp_bubbles_once` 的 eval 往返慢于 200 ms，回复气泡会被打上 run token → `reply_is_stale` 判 stale → 回合卡到 240 s 超时。本轮 first 38734 ms 正常收下（打戳跑在回复之前），属潜在 flake，文档未提。缓解：mock 侧加 `delay=1000`，或在文档写明这个 flake。
4. **文档坑 2 措辞「mock 页里 `sends` 停在上次的 1」与 `events.jsonl` 不符**（`VERIFICATION.md:1784`）— 那次 5682 ms 重跑的 NOREPLY 事件是 `send=3`（`1797672986447`），页面此前已发 2 次（首跑 first 的 `send=1/2`），`sends` 停在 2 不是 1。结论（页面未重载、`noreply=first` 不再拦第一发）不变，只是数字错，改成「停在上次的 2」即可；另外 5682 ms 只有 `events.jsonl` 单条 `send=3` 旁证，对应 `.out` 已被覆盖，留档里查不到这个数。
5. **`git diff --stat -- rust/` 声明不实 + timeout 留档尾多一行 `EXIT 0`** — `git diff --stat -- rust/` 实测是 `rust/README.md`（35 行）+ `site.rs`（56 行）两份，「唯一源码改动」才准确；另 `run26.b29.timeout.out` 末尾是 `ASSERTIONS all passed\nEXIT 0\nEXIT 0\n`（first / negative 只有一行 `EXIT 0`），疑似重复重定向 / 追加，不影响结论但留档不自洽。
6. **缺口长行未收录本轮两条新缺口**（`VERIFICATION.md:1795` 末尾追加段）— 长行带了「停滞补发真站仍未触发」和全部数字，但没带轮次段「未改 / 仍缺」（`:1788-1790`）里的另外两条：(a) first 模式补发后第二次发送的回复被当本回合回复收下，第一次回复若晚到（如 35 s）会怎样未测；(b) `run26` first 依赖删号重建、timeout 约 8 分钟不宜频跑。而 `:1791` 写「其余缺口见下」，容易读成这两条也在下面长行里；长行补一句即自洽。

### 其它核查结果（相符，无问题）

- 单测断言质量：8 条无恒真项——`:68` 钉覆盖命中（E1 证红）、`:69` 钉端口精确（E2 证红）、`:70` 钉空覆盖不命中（防硬编码 localhost）、`:71/:72` 钉真 muse 域名与子域不受影响、`:73` 钉解析失败分支仍 false、`:74` 钉 `starts_with("http")` 门（去掉它 `contains("muse.ai")` 会命中）、`:75` 只比 `:68` 多一个无关项且把 `"x"` 放第二位（若实现改成只取首项仍绿，鉴别力弱但不恒真）。单测直接传 `&[String]` 调 `is_muse_host_with`，不受开发机 `MUSEDESK_TEST_MUSE_HOSTS` 影响，确定性好；代价是钉住 helper 名字与签名（同模块单测可接受）。
- 覆盖逻辑边界推演（读代码 + `url` crate 语义）：`http://user:pass@127.0.0.1:8799/` → host `127.0.0.1` port 8799 命中（真 host 就是它，合理）；`http://127.0.0.1:8799@evil.com/` → host `evil.com`、无端口 → authority `evil.com` 不命中（安全方向）；`http://[::1]:8799/` → `host_str()` 带方括号，authority `[::1]:8799`，配置要按带括号写；URL host 已 `to_ascii_lowercase`，大写 URL 也命中；`https://127.0.0.1:8799` 同样命中（只看 authority 不看 scheme）；`https://muse.ai.evil.com` 仍 false（`ends_with(".muse.ai")` 不匹配）；解析失败分支仍是旧的 `contains`，与改动前一致。
- 开销 / 一致性：回合循环里 `is_muse_host(&account.url)` 位于 `REPLY_TICKS_PER_POLL`（5 tick × 300 ms = 1.5 s）门之后（`bot_cmds.rs:837-866`），每 1.5 s 读一次环境变量，开销可忽略；同一回合内外部改环境变量会中途翻转 muse 判定，debug-only，无实际影响。
- 工作区：写完本段后 `git status --short` 为 ` M VERIFICATION.md`、` M rust/README.md`、` M rust/crates/musedesk-runtime/src/site.rs`、` M REVIEW.md`；`rust/target` 未被跟踪，本轮重编未污染工作区。

### 主线程处理（rev41 之后，commit 前）

rev41 判 PASS（高 0 / 中 0 / 低 6）。源码 / 构建零改动（`site.rs` 不动、不重编），六条低全部只补文档 / 清理留档：

- **低 1（`test_muse_hosts()` 解析与 debug / release 分支无单测）** — 不改，入档：`VERIFICATION.md` 第二十六轮「未改 / 仍缺」新增一行写明（改坏解析只会让 `run26` 的 `sends.length` 断言红）；下一轮可把解析拆成纯函数 `parse_muse_hosts(value)` 并加 `" 127.0.0.1:8799 ,, MUSE.AI "` 断言。
- **低 2（`Url::port()` 默认端口归一，`http://HOST:80` 的 authority 退化成裸 `HOST`）** — 不改，入档：同段新增一行写明「覆盖表里写 `HOST:80` 会静默不命中」；本轮 mock 用 8799 不受影响。
- **低 3（覆盖把 8799 一并纳入发送后打戳，200 ms 回复落进打戳窗口是潜在 flake）** — 不改，入档：同段新增一行写明（本轮 first 38734 ms 正常，未复现；要缓解可给 mock 加 `delay=1000`）。
- **低 4（坑 2 措辞「`sends` 停在上次的 1」与 events.jsonl 不符，5682 ms 无 `.out` 留档）** — 已改文档：`VERIFICATION.md` 第二十六轮坑 2 改成「停在上次首跑留下的 2（那次的 send 事件是 `send=3`）」，并注明 5682 ms 那次输出被随后成功的重跑覆盖、只剩 `events.jsonl` 的 `send=3` 旁证；`rust/README.md` 同句改成「the page still held the earlier run's two sends (`send=3`)」。
- **低 5（`git diff --stat -- rust/` 还有 `rust/README.md`；timeout 留档尾多一行 `EXIT 0`）** — 前者只是复审提示里的说法、文档正文写的是「唯一源码改动是 `site.rs`」（`git diff --stat -- rust/crates/.../site.rs` 为 `55 1`），不改；后者已清：`verify-shell/run26.b29.timeout.out` 末尾重复的 `EXIT 0` 行删掉（脚本自印 + shell `echo` 追加各一行所致）。
- **低 6（缺口长行未收录 first 晚到回复 / 删号重建 / timeout 8 分钟）** — 已补：`VERIFICATION.md` 缺口长行第二十六轮段末尾加上「first 补发后第二次发送的回复被当本回合回复收下、第一次回复晚到（如 35 s）未测；`run26` first 依赖删号重建、timeout 约 8 分钟不宜频跑」，轮次段「其余缺口见下」同步改成指向长行已收录这两条。

文档行尾复查：`VERIFICATION.md` 纯 CRLF（CR=LF=1828）、`rust/README.md` 纯 CRLF（CR=LF=1412）、`REVIEW.md` 纯 LF、结尾恰好一个 `\n`。本轮未改源码 / 未重编，构建仍是第 29 次构建（48.09 s、墙钟 48.32 s，PID 28116，CDP 62982）。

## § rev42

结论：**PASS**（高 0 / 中 0 / 低 8）。P8.25 的补发尾吸收逻辑与声明一致：三个文件的改动面、行尾、`git diff --check`、desktop 16 passed、runtime 1/23/13/4/26/13/10/0、smoke 26 全部实测复现；E1 / E2 / E3 三条对照实验我自己重跑，panic 行号与文案逐字对上；仓外留档（build 30 五份 `.out` + `builds.log` + `events.jsonl`）逐项对得上数字，且 `events.jsonl` 独立佐证三跑的 gap。尾分支与 `candidate` / `stable` / `stall_resend_due` / `tail_deadline` 的交互未发现打架（不会触发第二次补发、不会把已结算回合变成 240 s 超时）；只有 8 条不阻塞的低（守卫探针失败被当「另一条」、`tail_stable` 不重置、快照失败时尾吸收空转、补发失败也 arm 尾窗口、文档一处行数算错、三处行号小偏、仓外脚本注释数字、`run26` 上界与 budget 零余量）。

### 逐条核对

- **`git status --short`**：实测只有 ` M VERIFICATION.md`、` M rust/README.md`、` M rust/apps/desktop/src/bot_cmds.rs` 三个文件，与声明一致（本轮跑测试后仍只有这三个 + 我改的 `REVIEW.md`）。
- **`git diff --numstat`**：`47 1 VERIFICATION.md` / `48 2 rust/README.md` / `120 3 rust/apps/desktop/src/bot_cmds.rs`——源码 `+120 −3` 与声明一致。但 `git show HEAD:rust/apps/desktop/src/bot_cmds.rs | wc -l` = **1666**（rev41 也记的是 LF=1666），1666 + 120 − 3 = 1783，所以文档「1673 → 1783 行」的起点写错（见低 5）。
- **行尾（python 逐字节）**：`VERIFICATION.md` CR=1874 / LF=1874 / 裸 LF=0（纯 CRLF）；`rust/README.md` CR=1458 / LF=1458 / 裸 LF=0（纯 CRLF）；`rust/apps/desktop/src/bot_cmds.rs` CR=0 / LF=1783 / CRLF=0（纯 LF）；`REVIEW.md` 改前 CR=0 / LF=2488 且结尾恰好一个 `\n`。全部与声明一致。
- **`git diff --check`**：无输出、exit 0（只有 git 自己的 LF→CRLF 提示，`core.autocrlf=true` 的既有配置）。
- **`cargo test --manifest-path rust/Cargo.toml -p musedesk-desktop --offline`**：实测 **16 passed**（0 failed），含新单测 `resend_tail_absorbs_the_other_sends_late_reply` 与既有 `cold_start_wait_and_stall_resend_are_wired_into_the_turn`。
- **`cargo test --manifest-path rust/Cargo.toml -p musedesk-runtime --offline`**：实测 1 / 23 / 13 / 4 / 26 / 13 / 10 / doc-tests 0，全部 0 failed，与声明 1/23/13/4/26/13/10/0 一致。
- **`node rust/scripts/extract_fences_smoke.mjs`**：实测 `26 passed, 0 failed, 26 total`，exit 0。
- **`cargo check --manifest-path rust/Cargo.toml -p musedesk-desktop --offline`**：`Finished dev profile` 无任何 rustc 警告（只有 `~/.cargo/config` 弃用提示），与声明一致。
- **E1（去掉尾吸收，结算即返回）**：我把 `:901-909`（9 行）替换成单行 `return Ok(NodeOutput::reply(current));`（行数 −8）→ 实测 `panicked at apps\desktop\src\bot_cmds.rs:1731:137: called \`Option::unwrap()\` on a \`None\` value`，与声明逐字一致（`i_settle` 的 `find(...).unwrap()` 落空，行号因删 8 行从 1739 变 1731）。
- **E2（`tail_stable >= need_stable` → `>= REPLY_STABLE_POLLS`）**：实测 `panicked at apps\desktop\src\bot_cmds.rs:1763:9: the tail returns the settled answer, never the late bubble`，与声明一致。
- **E3（去掉结算兜底恢复块，含 2 行注释共 7 行）**：实测 `panicked at apps\desktop\src\bot_cmds.rs:1771:12: called \`Option::unwrap()\` on a \`None\` value`，与声明一致（`i_restore` 落空）。
- **恢复**：三次实验后都从 `E:/第二电脑/Muse desk/verify-shell/bot_cmds.p8.25.bak` 还原；`sha256sum` 前后同为 `97a8755c7269e4c5e52e3296b3d7a9933f1d626fa9ae6a281016147df993dbf6`，`cmp` 一致；再跑 `cargo test -p musedesk-desktop --offline` 实测 **16 passed**，`bot_cmds.rs` CR=0 / LF=1783（纯 LF）。
- **留档 `run27.b30.out`**：`elapsedMs 45520`、`p1 proj-1a28ddfa900-0` / `p2 proj-1a28ddfa90a-1`、turn1 `out = SECOND-FAST#2`、`dispatches 3` / `events 10` / `bot`·`in`·`out` 三节点 `["done",1]`、turn2 `5632 ms` / `out = SECOND-FAST#3`、`sends count 3` / `gaps [31201, 13450]`、`ASSERTIONS all passed` / `EXIT 0`——逐项与文档一致。
- **留档 `run27.b30.rerun.out`**：`45550 / 5638 ms`、`gaps [31189, 13490]`、`out SECOND-FAST#2 / SECOND-FAST#3`、`proj-1a28de0907f-2` / `proj-1a28de09088-3`、全绿 ✓。
- **留档 `run27.b30.notail.late40.out`**：`turn1 37905 ms` / `out SECOND-FAST#2`、`turn2 7180 ms` / `out FIRST-LATE#1`、`gaps [31231, 5796]`、4 条 FAILURES（`t1-elapsed` / `gap-tail` / `t2-out` / `t2-out-late`）、`EXIT 1`——与文档一致，且证明无尾吸收时晚到回复确实落进下一回合。
- **留档 `run27.b30.late36.out`**：`turn1 71684 ms`、`out FIRST-LATE#1`、`gaps [31204, 39516]`、4 条 FAILURES、`EXIT 1`、`proj-1a28dda5b17-0` / `proj-1a28dda5b2c-1`——与文档一致（36 s 撞上补发回复自己的结算点 → 结算在晚到那条上 → 尾窗口等满 30 s，算术对得上：settle ~40 s + 30 s + 1.5 s 拍距 ≈ 71.7 s）。
- **留档 `run26.b30.first.out`**：`elapsedMs 69516`、`gaps [31211]`、`sends count 2`、`out NOREPLY-REPLY`、`bot ["done",1,…]`（attempt 1）、`proj-1a28de175ba-4`、`ASSERTIONS all passed` / `EXIT 0` ✓；`70000 − 69516 = 484 ms` 的「只剩 484 ms 余量」算得对。
- **`events.jsonl` 独立佐证**：`LATE` 三跑的 send ts 差值——`1797676501965 / 1797676533196 / 1797676538992` = 31231 / 5796（无尾吸收）；`1797676577182 / 1797676608383 / 1797676621833` = 31201 / 13450（b30）；`1797676636245 / 1797676667434 / 1797676680924` = 31189 / 13490（rerun）；`latefirst=36000` 的 `1797676229874 / 1797676261078 / 1797676300594` 差值 31204 / 39516 与 `.out` 的 `gaps` 全等。另：无尾吸收那跑 turn1 的 `at 1797676538037` 比 send #3（`1797676538992`）早 955 ms，有尾吸收那跑 turn1 的 `at 1797676620976` 比 send #3（`1797676621833`）早 857 ms，说明两跑都是「回合返回后才发下一回合」，串台与否只取决于晚到气泡落地的时刻，与文档叙述一致。
- **`builds.log` build 30 行**：`47.34 s (重编 16.93 s / 无尾吸收对照 34.52 s)`、`PID 3404`、`CDP 60612`、五个数字串与文档逐项一致；build 30 首行 47.34 s 与「首次 47.34 s」一致。
- **文档位置**：`VERIFICATION.md:1796` 第二十七轮段、`:1842` `### 未验证 / 已知缺口（真壳后）`（新段在它之前）；缺口长行末尾在 `停滞补发真站仍未触发，` 之后接上第二十七轮段并以「非 muse 不补发/不开尾窗口无端到端跑。」收尾，与 `rust/README.md:1255` 的 Twenty-seventh pass（在 `:1293` Launch note 之前）和 `:1382` 的 Next (P7+) 段尾追加一致。
- **源码逐行**：常量 `:306`、`REPLY_STALL_RESEND_MS` 注释 `:294-297`、`resend_tail_done` `:726-728`、状态 `:826-831`、尾分支 `:876-895`（`:896` 是 `} else if`）、`fresh_other` `:881-882`、两拍稳定 `:883-889`、`resend_tail_done(...)` 返回 `:890-895`、结算块 `:898-910`（plain return `:901-903`、hold `:906-907`、arm `:908-909`）、恢复块 `:936-942`、超时分支 `:943-944`、单测 `:1726-1781`——除低 6 的三处小偏外全部对得上。
- **逻辑审视（题目点名的六处）**：
  - `stall_resend_due` 的 `candidate.is_empty()` 实参在尾阶段不会误触发第二次补发：尾阶段 `resend_ok + resend_failed` 恒 ≥ 1，`attempts < REPLY_STALL_MAX_RESENDS(1)` 为假；即便流式臂把 `candidate` 清空也一样（`:916-922`）。
  - `Ok(true)` 流式臂清 `candidate` 后的行为：循环结束后 `:938-942` 用 `settled.take()` 兜回，`candidate` 非空时直接走 `Ok(NodeOutput::reply(candidate))`（`:984`），两种路径都返回已结算答案，不会落到 240 s 超时。
  - `tail_deadline` 与总 `deadline` 的关系：`tail_deadline` 初始等于 `deadline`，arm 后是 `now + 30 s`，理论上可超过 `deadline`（结算落在最后 30 s 时）；此时循环在 `:835` 按 `deadline` 退出，`candidate` 仍持有已结算文本（或由恢复块补回），返回 `Ok(reply(settled))`，不会超时——行为正确，但文档没写这层截断（可并入下轮文档）。
  - 就地改写同 id 的盲区：`current_id == settled_id` → `fresh_other` 恒假 → 尾窗口等满 30 s 返回已结算文本，与「未改 / 仍缺」第 2 条一致。
  - 尾窗口按「结算时刻 + 30 s」而非「补发时刻」：与文档一致，且 `latefirst=36000` 实测正是这一语义的代价（多等满 30 s）。
  - `settled.clone()` 不是每拍开销：它在 `if resend_tail_done(...) { return ... }` 里，只在返回那一拍求值一次；`unwrap_or_default()` 在该分支内不可达（`settled` 进循环后只会被赋值、不会被 take，`take()` 在循环之后）。改成 `settled.take()` 可省一次 ≤32 KB 的拷贝，纯属口味。

### 高 / 中 / 低（新发现）

高：无
中：无
低：

1. **尾分支把「守卫探针失败」当成「另一条消息的气泡」**（`bot_cmds.rs:881-882`）— `current_id` 在 `guard == None` 时是空串（`:875`），`settled_id` 非空时 `current_id != settled_id` 为真；`reply_is_stale` 对 `guard == None` 走文本回落（`:569-578`），而已结算气泡的文本既不是 `baseline`、也不在 `bubbles.keys` 里 → 判「不 stale」→ `fresh_other = true`。触发条件：尾窗口里 `read_bubble_guard` 连续 3 个整拍（4.5 s）返回 `None`（eval 4 s 超时或解析失败）而 `last_reply` 仍成功 → 尾窗口以「已结算气泡自己」为 other 提前结束（`tail_stable` 到 2），真晚到回复漏吸收，下一回合仍可能吃它。改法一行：`!current_id.is_empty() && current_id != settled_id && …`。
2. **`tail_stable` 在 `fresh_other == false` 与流式臂都不重置**（`bot_cmds.rs:883-889`、`:839-852`）— 主路径 `stable` 在 stale 时清零（`:897`）、在 `Ok(true)` 臂连 `candidate` 一起清（`:848-850`）；尾路径只在换候选时清零，stale / 空读 / 流式拍都不清。于是「两拍相等」不要求连续（`Y` / 空读 / `Y` 也算 2），流式中的晚到气泡也可能靠旧计数提前收口。单测提示语 `the late bubble needs the same two-equal-poll settle as the main path`（`:1763`）因此略夸大。建议补一个 `else { tail_stable = 0; }` 并在 `Ok(true)` 臂清 `tail_candidate`/`tail_stable`（同时把断言文案改成「连续」）。
3. **预发送快照失败（`bubbles.ok == false`）时尾吸收整体退化为空转 30 s**（`bot_cmds.rs:870-875` + `:826-831`）— 此时 `guard` 恒 `None` → `settled_id` 与 `current_id` 恒为空串 → `current_id != settled_id` 恒假 → `fresh_other` 永远为假，尾窗口只能等满 30 s 且什么也吸收不了。这正是「空快照重拍」那条已知缺口的延伸，文档「未改 / 仍缺」没写，建议补一句。
4. **补发失败（`resend_failed == 1`）也 arm 尾窗口**（`bot_cmds.rs:901-909`）— 判据是 `resend_ok + resend_failed == 0` 才不 arm，但 `inject_message` 失败意味着压根没有第二发，不可能有「另一条」的晚到回复，尾窗口纯加 30 s 延迟。要么改判据为 `resend_ok == 0`，要么在文档写明这是有意的（失败也留窗口以防注入半成功）。
5. **文档行数算错**（`VERIFICATION.md:1802`）— 「`+120 −3`，1673 → 1783 行」：HEAD 是 **1666** 行（`git show HEAD:rust/apps/desktop/src/bot_cmds.rs | wc -l` = 1666，rev41 也记的是 LF=1666），1666 + 117 = 1783。改成「1666 → 1783 行」。
6. **三处行号小偏**（`VERIFICATION.md:1804` / `:1810` / `:1816`，`rust/README.md:1260` / `:1267` 同）— 常量写成 `:299-306`，实际注释从 `:300` 起（`:299` 是 `REPLY_STALL_MAX_RESENDS`）；尾分支写成 `:876-896`，实际分支体 `:876-895`（`:896` 是 `} else if`）；单测写成 `:1726-1779`，实际到 `:1781`（最后一条断言在 `:1780`、闭合在 `:1781`）。不影响阅读，顺手改。
7. **仓外 `run27_resend_tail.mjs` 头部注释与参数对不上**（`verify-shell/run27_resend_tail.mjs:4` 与 `:18`）— 第 4 行写「第 1 次发送的回包 42 s 后才到（FIRST-LATE#1）」，但 URL 是 `latefirst=40000`（40 s，不是 42 s）；第 18 行写「没有尾吸收时回合 1 在 ~36 s 就返回，send #3 会落在 ~37.5 s」，而第 8 行同一件事写的是「~38 s 就返回、~38.5 s」。只影响注释，断言与实测（37905 ms / 5796 ms）不受影响。
8. **`run26` first 的 elapsed 上界与脚本自己的等待 budget 相等，零余量**（`verify-shell/run26_stall_resend.mjs:118` 与 `:165`）— `budget = 90_000`，断言 `elapsed < 90_000`：真慢到 90 s 时 `res` 先变 `null`，报的是 `res null`（`[first-start]` 类）而不是 elapsed 断言失败，诊断会偏；旧版 70 s 上界对 90 s budget 有 20 s 余量。建议 budget 抬到 100 s 或断言上界收到 85 s。

### 其它核查结果（相符，无问题）

- 单测质量：新单测 12 组断言（`:1728-1779`）没有恒真项——常量值、`resend_tail_done` 三态、结算块 plain/hold/arm 顺序与 `settled = Some(current);` 恰 1 次、链头顺序 `i_guard < i_chain < i_settle`、`fresh_other` 两行、两拍稳定块、`resend_tail_done` 调用 + 返回已结算答案、恢复块在超时分支之前；E1 / E2 / E3 三条对照我实测都红，说明这些 needle 有鉴别力（同时也说明它钉的是源码文本而非行为，`resend_tail_done` 本身是平凡 OR，这条已在文档「未改 / 仍缺」披露）。
- `git diff` 三文件逐行读过：`VERIFICATION.md` 新增第二十七轮段 + 缺口长行追加；`rust/README.md` 新增 Twenty-seventh pass 段 + Next (P7+) 段尾追加；`bot_cmds.rs` 只加常量 / 纯函数 / 6 个状态变量 / 尾分支 / 结算处分支 / 恢复块 / 1 条单测，未动既有逻辑与既有 needle。
- 仓外：`mock_muse.py` 的 `?latefirst=<ms>` 实现与描述一致（`sends += 1` 后取局部 `n`，`late = LATEFIRST && n === 1 ? Number(LATEFIRST) : 0`，`wait = late > 0 ? late : delay`，文案 `FIRST-LATE#n` / `SECOND-FAST#n`）；`run27_resend_tail.mjs` 166 行、断言区间 [40 s, 65 s] / [27 s, 40 s] / [10 s, 25 s] 与文档一致；`run26_stall_resend.mjs:165` 已改 `>= 55_000 && < 90_000`，头部注释同步。
- 留档里多出一份未被文档引用的 `run27.b30.notail.out`（`latefirst=42000`，无尾吸收，turn1 37908 ms / gap 5831 / turn2 `SECOND-FAST#3`，2 红）——不影响结论，只是 42 s 档位下晚到回复落在回合 2 的发送之后，反而没串台，可作为「晚到时刻必须落在下一回合等待窗内才会复现」的旁证。
- 构建产物 / 工作区：本轮只在仓库里跑 `cargo test` / `cargo check`（增量），未重编真壳，`rust/target` 未被跟踪，`git status --short` 除三个声明文件外只有我改的 `REVIEW.md`。

### 主线程处理（rev42 之后，commit 前）

rev42 判 PASS（高 0 / 中 0 / 低 8）。源码 / 构建零改动（`bot_cmds.rs` 不动、不重编，build 30 即最终二进制），四条源码级低项入档下一轮，四条文档 / 脚本级低项当场改掉：

- **低 1（守卫探针失败被当成「另一条气泡」：`guard == None` → `current_id == ""` ≠ `settled_id`，`reply_is_stale` 走文本回落判不 stale → `fresh_other` 真，3 拍 ~4.5 s 提前收尾）** — 不改，入档：`VERIFICATION.md` 第二十七轮「未改 / 仍缺」新增一行写明现象与修法（`!current_id.is_empty() && …`）；守卫探针连续失败本就罕见，下一轮补。
- **低 2（尾阶段 `tail_stable` 在 `fresh_other == false` 与流式臂都不清零，「两拍相等」不要求连续；单测文案略夸大）** — 不改，入档：同段新增一行。
- **低 3（预发送快照失败 `bubbles.ok == false` 时 `settled_id` / `current_id` 恒空 → `fresh_other` 恒假，尾窗口空转 30 s）** — 不改，入档：同段新增一行。
- **低 4（`resend_failed == 1` 也 arm 尾窗口：注入失败并没有第二发，纯加 30 s 延迟）** — 不改，入档：同段新增一行。
- **低 5（`VERIFICATION.md:1802`「1673 → 1783」行数错，HEAD 是 1666 行）** — 已改文档：改成「1666 → 1783」；`git show HEAD:rust/apps/desktop/src/bot_cmds.rs | wc -l` = 1666，1666 + 117 = 1783。
- **低 6（三处行号小偏）** — 已改文档：`VERIFICATION.md` 常量 `:299-306` → `:300-306`、尾分支 `:876-896` → `:876-895`、单测 `:1726-1779` → `:1726-1781`；`rust/README.md` 的 `:876-896` 与 `(:1726-1779)` 同步改。其余行号（`:826-831`、`:901-903`、`:906-909`、`:881-882`、`:883-889`、`:890-895`、`:936-942`、`bot_cmds.rs:1731:137`）复审核对无误。
- **低 7（仓外 `run27_resend_tail.mjs` 头注释与参数不符）** — 已改脚本：`:4` 的「42 s 后才到」改成「40 s 后才到」，`:18` 的「~36 s 就返回，send#3 会落在 ~37.5 s」改成「~38 s 就返回，send#3 会落在 ~38.5 s」（与实测 37905 ms / gap 5796 ms 一致）。
- **低 8（`run26` first 的 budget `90_000` 与断言 `< 90_000` 相等，真慢到 90 s 会先报 `res null`）** — 已改脚本：`verify-shell/run26_stall_resend.mjs` 的 first 预算 90 s → 100 s（断言仍 `< 90_000`）。

本轮未改源码 / 未重编：构建仍是第 30 次构建（47.34 s，PID 3404，CDP 60612，`musedesk-desktop` 16 passed，runtime 1/23/13/4/26/13/10/0，smoke 26/26）。行尾复查：`REVIEW.md`、`bot_cmds.rs` 纯 LF；`VERIFICATION.md` 纯 CRLF（CR=LF=1878）、`rust/README.md` 纯 CRLF（CR=LF=1458）；`git diff --check` 无输出。

## § rev43

结论：**REVISIONS_REQUIRED**（高 0 / 中 1（阻断）/ 低 9）。P8.26 的改动面、行号、行尾、测试与仓外留档本身都对得上（desktop 17 passed、runtime 1/23/13/4/26/13/10/0、smoke 26、`git diff --check` 干净；`run28.b31.out` / `run28.b31.noreload.out` / `run27.b31.out` / 三份 probe 留档 / `builds.log` 的数字逐项核对一致；`theater_cmds.p8.26.bak` 与现文件 sha256 同为 `d5ba34ca7807d441…`，还原是字节级的），E1/E2/E3 的 panic 行号列号算术也与源码自洽。**但 `wait_for_composer` 的重载是电平触发、间隔 5 s，短于真站实测的导航超时（36 s 落到 chrome-error / `ERR_TIMED_OUT` 直连 49.7 s 超时），而重载后的待定导航期间旧的 chrome-error 文档仍是当前文档 → 探针继续为真 → 每 5 s 一次 `win.navigate()` 把进行中的导航掐掉重来。** 主机慢但可达（首字节 >5 s）时页面永远提交不了，`wait_for_composer` 只能等到超时——这正好是用户第 ② 项要解决的场景，三个相位都没覆盖（A/B 是毫秒级成功，C 是 RST 秒失败），文档却把「恢复压到 ≤5 s」写成了无条件结论。另有 9 条低。

### 逐条核对

- **`git status --short`**：6 个 ` M ` 文件，与声明一致（我跑 `cargo test` / `cargo check` 后仍只有这 6 个 + 我要写的 `REVIEW.md`）。
- **`git diff --numstat`**：`52 1 VERIFICATION.md` / `34 1 rust/README.md` / `3 3 rust/apps/desktop/src/bot_cmds.rs` / `96 7 rust/apps/desktop/src/theater_cmds.rs` / `17 0 rust/crates/musedesk-runtime/src/theater.rs` / `5 0 rust/crates/musedesk-runtime/tests/p2_parity.rs`。`git show HEAD:<f> | wc -l`：theater_cmds **351**、theater.rs **209**、p2_parity **549**、bot_cmds **1783** → 351+96−7=440、209+17=226、549+5=554、1783 不变，行数与声明一致；**`theater_cmds.rs` 的「`+89 −10`」写错（见低 1）**。
- **行尾**：`theater_cmds.rs` CR=440 / LF=440（纯 CRLF）、`VERIFICATION.md` CR=LF=1929、`rust/README.md` CR=LF=1491；`theater.rs` / `p2_parity.rs` / `bot_cmds.rs` 保持 LF（`git diff` 的 LF→CRLF 提示是 `core.autocrlf=true` 既有行为）。`git diff --check` 无输出、exit 0。
- **`cargo test --manifest-path rust/Cargo.toml -p musedesk-desktop --offline`**：实测 **17 passed**，含 `theater_cmds::tests::wait_for_composer_reloads_a_chrome_error_page`。
- **`cargo test --manifest-path rust/Cargo.toml -p musedesk-runtime --offline`**：实测 1 / 23 / 13 / 4 / 26 / 13 / 10 / 0，全 0 failed。
- **`node rust/scripts/extract_fences_smoke.mjs`**：`26 passed, 0 failed, 26 total`。
- **`cargo check -p musedesk-desktop --offline`**：`Finished dev profile`，无 rustc 警告。
- **源码行号**：`theater.rs:38-53` `IS_ERROR_PAGE_SCRIPT`、`p2_parity.rs:52-56`、`theater_cmds.rs:22` 导入 / `:104-107` 常量 / `:109-116` 纯函数 / `:118-144` `wait_for_composer` / `:126-128` composer 先判 / `:129` error 探针 / `:130-131` since_last / `:133` 打戳 / `:134-136` parse+navigate / `:139-142` deadline+250 ms / `:208-227` `theater_wait_composer`（`:211` State、`:216-225` 取 url、`:226` 调用）/ `:311`、`:318`、`:365`、`:377` 调用点 / `:392-440` 单测；`bot_cmds.rs:749`、`:758`、`:1657`。全部对得上。
- **调用点齐全**：全仓 `grep wait_for_composer` 只有 theater_cmds 5 处 + bot_cmds 2 处（外加测试文本），无遗漏的两参调用；`theater_wait_composer` 只注册在 `main.rs:517`，无前端调用方，加 `State` 不改 JS 接口（run28 的 `invoke("theater_wait_composer", {accountId, timeoutMs})` 在 build 31 上成功返回 true）。
- **E1 / E2 / E3**：受只读约束我没有改源码重跑，按源码核算 panic 位置：E1 删 `:129-138`（10 行）后 `i_err` 行 418 → 408，列 92 正好落在 `.unwrap()` 的 `.` 上；E2 `:400:9` 是 `assert_eq!` 起点；E3 `:423:96` 是 `i_set` 的 `.unwrap()`。三条与声明一致（**「前移 9 行」写错，见低 3**）。
- **留档 `run28.b31.out`**：A `ageMs 55908 / quietMs 6194 / bursts 25`、`result true / elapsedMs 265`、页面 `http://127.0.0.1:8797/chat?tag=ERRREL` / title `mock-muse ERRREL` / `composer true`；B `ageMs 42079 / quietMs 20691 / bursts 14`、`elapsedMs 6658`、`status completed`、三节点 `["done",1,""]`、out 含 `[ERRREL] echo:`；C `result false / elapsedMs 6075`、页面仍 chrome-error；`ASSERTIONS all passed` / `EXIT 0`——与文档逐项一致。
- **留档 `run28.b31.noreload.out`**：A `result false / 20067 ms`、仍 chrome-error；B `18431 ms` completed；C `6086 ms` false；`FAILURES` 4 条（A-result / A-elapsed / A-page / B-elapsed）、`EXIT 1`——与文档一致。
- **留档 `run27.b31.out`**：turn1 45585 ms `SECOND-FAST#2`、turn2 5631 ms `SECOND-FAST#3`、`sends count 3 / gaps [31194, 13498]`、`ASSERTIONS all passed` ✓。
- **留档 `probe_err_idle.b31.noreload.out`**：`recovered after 1554 ms`、页面变 `http://127.0.0.1:8797/chat?tag=IDLE` ✓。**`probe_err_retry150.b31.noreload.out`**：162 条连接 ✓、30 s 静默窗 39.55→69.57（30014 ms）与 91.82→121.83（30009 ms）✓；**「35 串」与留档不符（见低 2）**。
- **`builds.log` build 31 行**：`88 s (无重载对照 99 s / 还原重编 112 s)`、`PID 39740`、`CDP 63319`、`run28.b31.out 全绿 (A true 265 ms / B 6658 ms / C false 6075 ms)`、`run28.b31.noreload.out 4 红 (A false 20067 ms / B 18431 ms)`、`run27.b31.out 45585 + 5631 ms` ✓（PID 归属见低 9）。
- **判别力（静默窗假设）**：成立且有数据支撑。`probe_err_retry150` 的串间间隔只有 1 s / 5 s / 30 s 三档（串内相邻连接 1–31 ms），连续 6 s 无连接意味着已越过 1 s、5 s 两档、落进 30 s 档；两个无重载相位（A 20067 ms、B 18431 ms 才靠 Chromium 自己恢复）反证静默窗确实成立，所以「有重载 265 ms / 无重载 >20 s」的差异只能来自重载本身，不是 mock 起来后 Chromium 自己救回来的。
- **`theater_cmds.p8.26.bak`**：sha256 `d5ba34ca7807d441db8fd736053a5c31f0687ad860f60eb2225fe8db5fbcafe7`，与现文件 `cmp` 一致（对照构建还原是字节级的）。

### 高 / 中 / 低（新发现）

高：无

中（阻断 1 条）：

1. **5 s 重载间隔短于实测导航超时，重载后的待定导航期间旧 chrome-error 文档仍是当前文档 → 每 5 s 一次 `win.navigate()` 把进行中的导航掐断重来**（`theater_cmds.rs:129-138`）
   - 探针只读当前文档（`theater.rs:44-53`：`location.protocol` / `#main-frame-error` / `body.neterror`），区分不了「导航失败后的错误页」和「导航进行中、旧错误页仍在显示」。Chromium 在新文档提交前保留旧文档（在错误页上点重载时页面会一直显示旧错误页，直到新尝试有结果），所以待定导航期间 `IS_ERROR_PAGE_SCRIPT` 仍返回 true。
   - `error_page_reload_due(Some(≥5000))` 为真（`:111-116`）→ 第 5 s 再 `navigate()`（`:132-136`），把上一个导航取消重来。
   - 本项目自己的实测：P8.19 记「首次导航 36 s 落到 chrome-error」「muse.ai 不可达 `ERR_TIMED_OUT`，curl 直连 49.7 s 超时」（`VERIFICATION.md:1899` 长行）。即真站一次导航要几十秒才有结果，远大于 5 s。
   - 三个相位都没覆盖 >5 s 的待定导航：相位 A/B 的 mock 在 265 ms / 6.6 s 内完成（`run28.b31.out:6`、`:13`），相位 C 是死端口 RST 秒失败（`:17`）；计数口也是 accept 即断（`run28_chrome_error_reload.mjs:55-58`）。
   - 后果：(1) 主机慢但可达（首字节 >5 s）时，每次重载都掐断上一次，页面永远提交不了，`wait_for_composer` 只能等到超时——比不改还差（不改时那一次导航会完成，`probe_err_idle` 实测 mock 起来 1554 ms 自恢复）；(2) 主机 connect 挂住（21–50 s）时，90 s 预算里每 5 s 新开一条连接、每次都被自己掐断，是 18 次半截连接而不是 18 次完整重试（文档 `VERIFICATION.md:1890`「90 s 预算 ≈ 18 次」只数了次数，没算每次取消上一次）。
   - 文档把「重载把恢复从最坏 ~30 s 压到 ≤5 s」当无条件结论（`VERIFICATION.md:1852`、`rust/README.md:1311-1313`），没限定「主机响应 <5 s」，也没进「未改 / 仍缺」（`VERIFICATION.md:1887-1894`）。
   - 修法（二选一，均不影响现有断言）：(a) 电平触发改「新错误文档触发」——探针改成返回 `performance.timeOrigin`（新错误文档必变，非错误页返回 0），主机侧存 `last_error_origin: Option<f64>`，只有 `origin != last` 才 `navigate`（同文档还在显示 = 导航还在路上，不动），再叠 5 s 下限；(b) 一行止血——`ERROR_PAGE_RELOAD_GAP_MS` 5_000 → ≥40_000（大于实测 36 s 导航超时）。首次命中仍立即重载，相位 A 的 `elapsed < 8000` 与相位 C 的 `[6000, 12000]` 都不受影响（首次重载在 t=0，第二次落在 40 s 之外）。
   - 另需补一个慢响应相位：TCP accept 后 sleep 8 s 再回 mock 页，断言有重载时页面仍能在 `wait_for_composer` 预算内提交——这是本轮唯一无法从现有留档判断的行为，我按只读约束没有在运行中的壳上做这个实验，属「无法独立验证」。

低：

1. **`+89 −10` 与 `git diff --numstat` 不符**（`VERIFICATION.md:1859`）— 实测 `96 7 rust/apps/desktop/src/theater_cmds.rs`（351+96−7=440）。改成「`+96 −7`」。
2. **「35 串」与留档不符，且「串内 ~1 s 间距」说反了**（`VERIFICATION.md:1852`、`VERIFICATION.md:1899` 长行、`rust/README.md:1311`）— 按 `run28` 自己的 500 ms 归并规则（`run28_chrome_error_reload.mjs:71-75`），`probe_err_retry150.b31.noreload.out` 是 **47 串**（162 条连接、每串 3–4 条都对；串间间隔 1 s / 5 s / 30 s 三档，串内相邻连接 1–31 ms，median 1 ms）。改成「47 串」「串间 1 s / 5 s」。
3. **「删块后行号前移 9 行」算错**（`VERIFICATION.md:1871`）— E1 删的是 `:129-138` 共 10 行，418 − 10 = 408 才与 `:408:92` 自洽。改成「10 行」。
4. **侧聊等待把错误页重载回账号入口 URL，可能静默发错会话**（`theater_cmds.rs:318`、`:377`；`bot_cmds.rs:758` 传的是 `&target.url` / `&account.url`）— 若 `open_new_side_chat` 之后页面落到 chrome-error，重载会回到主对话，随后 `inject_message` 在主页找到输入框、把消息发进主对话并返回 `ok: true`（改之前错误页上没有输入框，`inject_message` 会失败并报 `ERR_SEND_FAILED`）。触发概率低（SPA 点击不产生顶层导航），但后果是静默发错会话；要么侧聊等待不重载（传 `None` / 空 url 跳过），要么重载后若 composer 来自别的 URL 就判失败。
5. **每拍多一次 eval，拍距与超时上限都变长**（`theater_cmds.rs:126-142`）— 普通慢加载页上两次 `eval_value` 可能各吃满 2 s 超时 → 一拍 ~4.25 s（原来 ~2.25 s），composer 最多晚 ~2 s 才被发现；deadline 是事后判断（`:139`），实际超时 = `timeout_ms` + 最多 ~4.25 s（`:226` 的 12 s 预算最坏 ~16.3 s）。文档「deadline 判断与 250 ms 轮询照旧」没提这层放大。
6. **单测把行尾、缩进和调用点计数钉死**（`theater_cmds.rs:427` 钉 `\r\n` + 16 空格；`:429` `count() == 5`；`:434` / `:438` `!contains("TIMEOUT_MS).await")`）— 文件一旦被规范化成 LF（或 rustfmt 动这一行）测试就红而行为没变；后两条对未来合法的第 6 处调用或 `tokio::time::timeout(TIMEOUT_MS).await` 也会误红。`:427` 改成只钉 `let _ = win.navigate(parsed);` 更稳。
7. **`last_reload` 是单次调用内的局部变量**（`theater_cmds.rs:124`）— 同一流程里连着两次 `wait_for_composer`（`bot_cmds.rs:749`→`:758`、`theater_cmds.rs:311`→`:318`、`:365`→`:377`）各自从 `None` 起算，前一次刚重载过、下一次仍会立刻再导航一次；另外打戳（`:133`）在 `url.parse`（`:134`）之前，解析失败也占掉 5 s 窗口（当前 `validate_account` 强制 http(s)（`account.rs:121`），实际不会发生）。
8. **两处「已实测」没有留档**（`VERIFICATION.md:1853`）— 「`run28` 首版实测 A 1315 ms、B 8194 ms 全绿」：`run28.out` 已被末次全绿跑覆盖（与 `run28.b31.out` 字节相同，2023 字节），首版数据无从核对；`probe_err_page.mjs` 的 build 30 输出也没落盘，所以第三个 needle `body.neterror` 只有前两个（`location.protocol` / `#main-frame-error`）在 run28 输出里有实证（`mainErr:true`、`proto:"chrome-error:"`）。
9. **PID 39740 对应的是「还原重编 112 s」而不是「build 31 首次 88 s」**（`VERIFICATION.md:1879`、`:1899` 长行、`builds.log` build 31 行）— 39740 启动于 19:20:02，二进制 mtime 19:19:24；账号 id 时间戳也对得上：无重载对照 `acct-1a28e0314eb-6` = 19:14:56（早于 19:20:02），全绿跑 `acct-1a28e07eae0-0` = 19:20:13，`run27` `acct-1a28e09d630-3` = 19:22:19。文档把「首次 88 s」和 PID 39740 并排写容易读成同一个壳；建议写明「全绿跑用的是还原重编（112 s）那份二进制」。

### 其它核查结果（相符，无问题）

- 题目点名的几处：
  - **重载目标用 `account.url` 会不会把用户从合法页拽走**：不会——只有探针为真（chrome-error 文档）才导航，正常页不触发；`account.url` 与建窗时的 `WebviewSpec.url` 是同一个字符串（`view_spec.rs:29` 直接 clone），且 `validate_account` 强制 `http://` / `https://`（`account.rs:121`），所以 `url.parse::<tauri::Url>()` 实际恒成功，`if let Ok(parsed)` 是兜底。
  - **`HAS_COMPOSER_SCRIPT` 为真且页面是错误页**：不可能同时成立；代码先判 composer、`true` 直接 `return true`（`theater_cmds.rs:126-128`），错误页上没有 `textarea`（`run28.b31.out:3` `composer:false`）。
  - **错误页上 eval 的耗时**：相位 C 6075 ms 里 24 拍 × 2 次 eval、250 ms 睡眠占 6000 ms ⇒ 每次 eval ≈ 1.5 ms，不拖拍。
  - **`theater_wait_composer` 的 `lock()` 是否跨 await**：不跨——`let url = { … };` 在 `:216-225` 内结束（`?` 也在块内 return），`.await` 在 `:226`。
  - **`win.navigate` 在 WebView2 上是否同步返回**：Tauri 的 `WebviewWindow::navigate` 投递后立即返回 `Result`，不阻塞；错误被 `let _ =` 吞掉，下一拍（≥5 s）再试——与文档「先打戳后导航」一致。
  - **`last_reload` 成功后不重置**：函数 `return true` 即结束，无影响。
  - **`url.parse::<tauri::Url>()` 对 `about:blank` / 非法 url**：`normalize_url` 会把无 scheme 的输入补成 `https://…`、带非 http(s) scheme 的直接拒（`account.rs:103-115`），持久化的 `account.url` 一定可 parse。
- 单测的 needle 都拆成 `concat!` 两段，`include_str!` 不会自匹配（`:406-438`）；`error_page_reload_due` 四态断言覆盖 `None` / `0` / `4999` / `5000`。
- `IS_ERROR_PAGE_SCRIPT` 手写在 `theater.rs`（不在 `theater_scripts.rs` 生成文件里），与既有 `NEW_SIDE_CHAT_SCRIPT` 的 Tauri 适配先例一致，不动 `gen_theater_scripts.py`。
- 文档位置：`VERIFICATION.md:1846` 第二十八轮段到 `:1895`（`rev43 复审意见见 REVIEW.md`），缺口长行 `:1899` 末尾追加的第二十八轮句与轮次段数字一致；`rust/README.md:1293` Twenty-eighth pass 段、`:1424` Next 段尾追加句与正文一致。
- 构建产物 / 工作区：我只跑了只读的 `cargo test` / `cargo check` / `node` 冒烟，未重编真壳、未杀进程；壳 PID 39740 仍在跑（StartTime 19:20:02），CDP 63319 由子进程 24768 持有，mock 端口未动。

### 主线程处理（rev43 之后，commit 前）

rev43 判 REVISIONS_REQUIRED（高 0 / 中 1 / 低 9）。中 1 按复审建议 (a) 改实现（并在壳上实测否证了它的前提），其余逐条处置：

- **中 1（5 s 电平触发重载短于实测导航超时，担心每 5 s 把待定导航掐断）** — 已按建议 (a) 改实现；同时实测否证了「掐断」这一前提：`probe_slow14.b31.out`（build 31 旧逻辑，首字节 14 s 的慢主机）等待期间慢服务器只收到 **1 个请求**（atMs 18，14059 ms 提交，`theater_wait_composer` true）——5 s 一次的 `win.navigate(同 url)` 在这台 WebView2 上被去重、没发第二个请求也没掐断待定导航；相位 D（8 s 慢主机）在 build 31 上同样绿（true 8346 ms，hits 2）。改动仍落地：`IS_ERROR_PAGE_SCRIPT`（bool）换成 `ERROR_PAGE_ORIGIN_SCRIPT`（错误页返回 `String(performance.timeOrigin)`、真页 `""`；`probe_err_origin.b31.out` / `.b32.out` 实测每份错误文档一个新 origin），`error_page_reload_due` 改成「没见过的错误文档才重载（同文档 = 重载还在路上 → 不动）+ 5 s 下限 + 40 s 同文档兜底（> 36 s 导航超时）」，先 `parse` 成功再打戳（`:159-162`）。单测八态 + 八点顺序断言；E1（退回电平触发）/ E2（5_000→1_000）/ E3（40_000→10_000）/ E4（打戳挪到 parse 之前）实测红（`:435:9` / `:428:9` / `:429:9` / `:472:77`），恢复后 desktop 17 passed / runtime 1/23/13/4/26/13/10/0 / smoke 26。build 32（45 s，PID 32372，CDP 53005）：`run28.b32.out` A true 267 ms / B 6651 ms `[ERRREL] echo:` / C false 6080 ms / D slow true 8327 ms 全绿，`run27.b32.out` 45586 / 5632 ms 绿，`probe_err_origin.b32.out` false 16070 ms。文档同步重写（`VERIFICATION.md` 第二十八轮段 + 缺口长行、`rust/README.md` Twenty-eighth pass + Next 句），「未改 / 仍缺」补了前置条件（重载只在错误文档层面生效）与慢主机语义。
- **低 1（`+89 −10` 与 numstat 不符）** — 已改文档：`theater_cmds.rs` 现在 `+155 −7`（351 + 155 − 7 = 499）；同时写明 `VERIFICATION.md`（+63 −1）/ `rust/README.md`（+45 −1）/ `bot_cmds.rs`（+4 −4）/ `theater.rs`（+23 −0）/ `p2_parity.rs`（+8 −0）/ `REVIEW.md`（+86 −1）的 numstat（`git show --numstat 15a9714`）。
- **低 2（「35 串」与留档不符、串内间距说反）** — 已改文档：按 run28 自己的 500 ms 归并是 **47 串**，串内相邻连接 1–31 ms、串间 1 s / 5 s / 30 s 三档（`VERIFICATION.md` 第二十八轮段、缺口长行、`rust/README.md` 三处一致）。
- **低 3（E1「前移 9 行」算错）** — 已改文档：新 E1 不再是删块靠行号算，而是去掉 `last_origin != Some(origin)` 断在 `:435:9`；旧删块数字不再引用。
- **低 4（侧聊等待把错误页重载回主对话 → 静默发错会话）** — 已改源码：新增 `NO_RELOAD_URL = ""`（`theater_cmds.rs:117`），`wait_for_composer` 在 `url.is_empty()` 时整段重载逻辑跳过（`:152`）；三处侧聊等待 `theater_cmds.rs:346` / `:405`、`bot_cmds.rs:758` 改传 `NO_RELOAD_URL`，主等待 `:254` / `:339` / `:393`、`bot_cmds.rs:749` 仍传账号 url。单测断言两份文件侧聊处是 `NO_RELOAD_URL` 且不再有 `SIDE_CHAT_COMPOSER_TIMEOUT_MS, &target.url` / `&account.url`。
- **低 5（每拍多一次 eval，实际超时可超预算 ~4.25 s）** — 不改，入档：`VERIFICATION.md` 第二十八轮「未改 / 仍缺」新增一行（一拍最多 2 次 eval、各 2 s 超时、12 s 预算最坏 ~16.3 s），`rust/README.md` 同步一句。
- **低 6（单测钉 `\r\n`、`count() == 5`、负断言）** — 已改测试：去掉多行 `\r\n` needle（改 `body[..i_due].contains("!origin.is_empty()")` 这类无行尾切片断言）、去掉 `count() == 5` 与 `!contains("TIMEOUT_MS).await")` 两条负断言；余下源码文本 needle 是本文件既有单测风格，入档。
- **低 7（`last_reload` 局部变量 / 打戳先于 parse）** — 已改：打戳挪到 `parse` 成功之后（`:159-162`，E4 对照）；局部变量保持（每次等待独立起算才是正确语义），侧聊等待改传 `NO_RELOAD_URL` 后同流程「前一次刚重载、下一次立刻再重」的窗口消失，入档。
- **低 8（`run28` 首版数据与 `probe_err_page` 未留档）** — 已改文档：不再把首版 1315 / 8194 ms 当证据，写明 `run28.out` 被末次覆盖、数字未留档；`body.neterror` 标明只在探针源码里、实际观测到的是 `location.protocol` 与 `#main-frame-error` 两个特征。
- **低 9（PID 39740 对应「还原重编 112 s」而非「首次 88 s」）** — 已改文档与 `builds.log`：build 31 行改为「首次 88 s / 无重载对照 99 s / 还原重编 112 s，PID 39740 是还原重编那份」；新增 build 32 行（45 s，PID 32372，CDP 53005，run28 四相位全绿 / run27 绿 / probe_err_origin false 16070 ms）。

本轮改 6 个仓库文件（`theater.rs` / `p2_parity.rs` / `theater_cmds.rs` / `bot_cmds.rs` / `VERIFICATION.md` / `rust/README.md`）+ `REVIEW.md`，重编真壳一次（build 32，45 s）。

## § rev44

结论：**REVISIONS_REQUIRED**（高 0 / 中 2 / 低 9）。P8.27 的改动面、数字、行尾全部核对得上：仓库里只有 `VERIFICATION.md`（1940 → 1968，`+29 −1`）与 `rust/README.md`（1502 → 1524，`+24 −2`）两份文档，行尾纯 CRLF（`CRLF = LF`，无裸 LF、无 `\r\r`），`git diff --check` 无输出、exit 0；`run29.muse.out` / `.v1.out` / `.v2.out` 里的 PID、项目 ID、bot ID、耗时、dispatches、artifacts、runs 状态与文档逐项对得上，盘上产物也能复验。**但「首跑踩到的形状差」一节的第 1、4 条挂在 `run29.muse.v1.out` / `.v2.out` 留档下，而 v1.out 里这两条都不存在（它崩在断言打印之前，既没有 FAILURES 也没有父项目 `out-1.md`），首跑版脚本又被现文件覆盖，「断言全错」无从复核；「首跑父 `out-1.md = "{}"`」只能靠盘上 `proj-1a28e2cfe58-6/artifacts/out-1.md`（实测 `{}`，2 B）与源码 `executor.rs:576` 间接确认。** 另外子项目盘面两条断言（`sg-child-disk` / `sg-child-no-artifacts`）没有非空前置守卫，目录缺失时双双恒真通过。其余 9 条低。

### 逐条核对

- **`git status --porcelain`**：只有 ` M VERIFICATION.md`、` M rust/README.md`，与「只改纯文档、未改源码、未重编」一致（我动笔前 `REVIEW.md` 是 clean 的）。
- **`git diff --numstat` / 行数**：`29 1 VERIFICATION.md`、`24 2 rust/README.md`；`git show HEAD:VERIFICATION.md | wc -l` = 1940 → 1940+29−1 = **1968** ✓；`git show HEAD:rust/README.md | wc -l` = 1502 → 1502+24−2 = **1524** ✓。
- **行尾（python 逐字节）**：`VERIFICATION.md` CRLF 1968 / LF 1968 / `\r\r\n` 0；`rust/README.md` CRLF 1524 / LF 1524 / `\r\r\n` 0；无混合行尾。
- **`git diff --check`**：无输出、exit 0。
- **段落位置**：`VERIFICATION.md:1908` 第二十九轮段起、`:1936` 是 `### 未验证 / 已知缺口（真壳后）`（新段在它之前），缺口长行 `:1938` 末尾追加第二十九轮句；`rust/README.md:1337-1357` Twenty-ninth pass 段在 `:1293` Twenty-eighth pass 之后、`:1359` Launch note 之前；`### Next (P7+)` 首条已改为 `:1376-1377` 的 `The Twenty-ninth pass ran … ; still unrun on the live site: concurrency / cancel.`，语义通顺。
- **`run29.muse.out` 对数字**：`state` 两个号 `acct-1a28888b5ad-0` / `acct-1a28888b60a-1`、url 均 `https://muse.ai`；bots `bot-1a288fa020f-0`（A）/ `bot-1a288fa5bcc-1`（B）/ `bot-1a28e2bc45f-2`（judge，绑 muse-A）。pool `proj-1a28e30cee4-b` **23043 ms**、dispatches **4**、`in/pool/out` 均 `["done",1,""]`、artifacts 3 份（`out-1.md` + 两个 `pool-bot-…-1.md`）、`runs.pool.output` `ok:2 / failed:0`、`out-1.md` 为 2 条 candidates（两号 `status/contract done`、`text POOL-OK`）；judge `proj-1a28e312924-c` **29233 ms**、dispatches **5**、四节点 done attempt 1、`runs.judge.output` `choice:1` / `judge:bot-1a28e2bc45f-2` / `out:JUDGE-OK` / `score:0` / `scores` 2 条（A choice 1、B choice 2）/ `keywords` 逐字 `["更简洁","更贴合指令（只回一行","judge-ok）的候选更好"]`、`judge-1.md` 逐字 `1\n\nARTIFACT\nstatus: DONE\nfiles: -`；subgraph 父 `proj-1a28e319b9c-e` **12305 ms**、dispatches **5**、`runs.sg.output` 逐字 `{"dispatches":2,"out":"SUB-OK","projectId":"proj-1a28e319b92-d"}`、父 `out-1.md` `SUB-OK`、brief events 含 `node.subgraph`、子目录前后同为 `{"artifacts/":"dir","project.json":"b2bb787c7906524a:968"}` —— `VERIFICATION.md:1916-1918` 逐项对得上。
- **首跑 / 二跑数字**：`run29.muse.v1.out:5/11/19` = 44011 / 34318 / 14349 ms；`run29.muse.v2.out:5/12/23` = 22034 / 35370 / 10256 ms；v2 唯一失败 `[sg-child-no-artifacts] child disk got artifacts: ["artifacts/","project.json"]`（`:29`）+ `EXIT 1` —— 与 `VERIFICATION.md:1916-1918` 的三组「首跑/第二跑」和 `:1926` 第 5 条一致。
- **盘上产物（只读）**：`proj-1a28e312924-c/artifacts/` 有 `judge-1.md`（33 B，逐字对）、`out-1.md`（`JUDGE-OK`）、两个 `pool-bot-…-1.md`（`JUDGE-OK\n\nARTIFACT\nstatus: DONE\nfiles: -`，两候选同文属实）；`proj-1a28e319b9c-e/artifacts/out-1.md` = `SUB-OK`；`proj-1a28e319b92-d/` 只有空 `artifacts/` + `project.json`；`proj-1a28e2cfe58-6/artifacts/out-1.md` = `{}`（2 B）。
- **源码交叉（只读）**：`split_keywords`（`rust/crates/musedesk-runtime/src/executor.rs:1743-1755`）的分隔符正是 `,`/`，`/`;`/`；`/`、`/`|`/`/` + 空白，且 `to_lowercase()`，文档「按空白与 `,，;；、|/` 切」「`judge-ok` 被小写化」与源码一致；`run_pool` 文档注释 `executor.rs:1099` 写 `Workers run **sequentially**`，「仍串行」有源码依据；`OutputFile` 返回 `Ok(json!({}))`（`executor.rs:576`），「`output_file` sink 转发 `{}`」有源码依据。
- **壳 / 端口**：`Get-Process -Id 32372` 存在（`musedesk-desktop`，StartTime 19:47:27），`127.0.0.1:53005` 处于 Listen（属 WebView2 子进程 10680）——与「仍 build 32，PID 32372，CDP 53005」一致。
- **`builds.log`**：末行 `build 32 未重编（沿用 build 32，PID 32372 / CDP 53005） 真站三节点 run29：…`，与声明一致。
- **受约束部分（未独立验证）**：我没有在运行中的壳上重跑 `run29`（只读约束），真站三节点的行为结论只能从三份 `.out` + 盘上产物 + 源码交叉判断。

### 对自审的复核

- 自审的「纯文档 + 仓外脚本/留档、未重编」成立：`git status` 只有两份 `.md`，源码零改动，`builds.log` 明写未重编，PID/CDP 与 build 32 行一致。
- 自审誊写的数字没有发现编造或抄错：三份 `.out` 里出现过的耗时、项目 ID、bot ID、dispatches、artifacts、runs 值都能对回去；`judge-1.md` / `out-1.md` 的内容在盘上逐字复验过。
- 自审标为「首跑踩到的形状差」的 5 条里，第 2、3、5 条有 v1 / v2 留档直接支撑；第 1、4 条只有结论没有留档（见中 1）。
- 自审「观察（未改 / 仍缺）」几条本身没错（关键词切分、`output_file` 只写节点值、sink 决定转发值、冷启动/重载未复测、rev42 低 1–4 未改），但「三相位均 attempt 1 一次过」「`bot_pool` 仍串行」的措辞强于本轮实测口径（见低 5、低 6）。
- 缺口长行 `VERIFICATION.md:1938` 追加句与正文数字一致，但其中「`output_file` sink 时 subgraph 转发 `{}`」同属首跑未留档观察（见中 1），其余均可从 `run29.muse.out` 复核。

### 高 / 中 / 低（新发现）

高：无

中（2 条）：

1. **首跑段第 1、4 条挂的留档里没有这两条证据**（`VERIFICATION.md:1920-1925`、`rust/README.md:1349-1354`）
   - `run29.muse.v1.out:19-29` 只有 subgraph 的 `project_start`（14349 ms）和 `TypeError: Cannot read properties of null (reading 'runs')` 栈，**没有任何 `FAILURES` 行，也没有父项目的 `brief` / `out-1.md` 输出**：v1 崩在断言汇总打印之前（脚本 `:325-326` 在全部相位之后才打 FAILURES / EXIT），所以「首跑脚本按 `{ok,candidates,failed}` 解析 `out-1.md` → **断言全错**」既无留档可复核，首跑版脚本也被现文件覆盖（`run29_real_stage_nodes.mjs` 已是改后版，连 `runs.pool.output` 的 `log` 都是 v2 才多出来的，v1.out 里没有 `[pool] runs.pool.output:` / `[judge] runs.judge.output:` 两行）。
   - 「首跑父 `out-1.md = "{}"`」不在 v1.out / v2.out 任何一行；它只能从盘上 `%APPDATA%/com.musedesk.rust/workspace/projects/proj-1a28e2cfe58-6/artifacts/out-1.md`（实测内容 `{}`，2 B）与源码 `executor.rs:576` 的 `Ok(json!({}))` 间接确认（我实测确认，结论本身是真的）。
   - 改法：把第 1、4 条的证据源改成「首跑父项目盘上 `out-1.md` = `{}` + `executor.rs:576`」，并删掉或改写「断言全错」（v1 没跑到断言汇总；能复核的只有 v1.out 里 `[pool] out-1.md` 打出的数组形状）。
2. **子项目盘面两条断言缺非空守卫，目录缺失时恒真**（`verify-shell/run29_real_stage_nodes.mjs:47-61`、`:306-307`、`:320-321`）
   - `snapDir` 对不存在的目录返回 `{}`（`:59`），而 `check(JSON.stringify(childBefore) === JSON.stringify(childAfter), "sg-child-disk", …)`（`:320`）与 `!Object.keys(childAfter).some(k => k.startsWith("artifacts/") && k !== "artifacts/")`（`:321`）都不要求快照非空：`projectsRoot`（`:33`，靠 `APPDATA` 拼）一旦解析错或子项目目录没落盘，两条断言 `{} === {}` / `[].some` 双双自动通过。
   - `sg-child-no-artifacts` 只看 `artifacts/` 前缀的键，项目根下的散落文件靠 `sg-child-disk` 兜，但后者同样受上面的退化影响。
   - 绿跑没有假绿（`run29.muse.out:22,27` 打印了 `{"artifacts/":"dir","project.json":"b2bb787c7906524a:968"}`，盘上也确认 `proj-1a28e319b92-d/` 只有 `artifacts/` + `project.json`），但断言本身无鉴别力：补一条 `Object.keys(childBefore).includes("project.json")` 类的前置断言即可。

低（9 条）：

1. **「目录前后 sha256 一致」/「byte-identical」用词强于实现**（`VERIFICATION.md:1918`、`rust/README.md:1348`）— `snapDir`（`:56`）只取 `sha256` 前 16 个 hex（64 bit）加字节数拼成 `hash:size`，不是全文 sha256、也不是逐字节比较；数字与行为一致，属措辞夸大，改成「sha256 前 64 bit + 字节数快照一致」。
2. **多条断言只查「非空 / ≥1」，不钉文档引用的字面值**（脚本 `:201` / `:313` / `:314` / `:315` / `:190` / `:240` / `:310`）— `pool-cand-text` 只查 `>= 1` 字符（不查 `POOL-OK`）、`sg-dispatches` 只查 `>= 1`（不查 2）、`sg-out` / `sg-parent-out` 只查非空（不查 `SUB-OK`）、三处 `runs` 循环只查 `state === "done"`（不查 `attempt === 1`）。文档写的这些值都是打印出来的观察（`run29.muse.out:6,7,13,15,24,25,26`），属实，但没被断言钉住，若用「已验证」口径要收窄成「观察到」。
3. **`node.subgraph` 事件括号细节未留档、部分未断言**（`VERIFICATION.md:1918`）— `brief`（脚本 `:155-159`）只打印事件类型，括号里的 `project proj-1a28e319b92-d: 2 dispatch(es), completed=true failed=false cancelled=false` 不在 `run29.muse.out`；断言 `:319` 只查 `project <child>` 与 `completed=true`，不查 `failed=false cancelled=false`。属「已断言未留档 + 尾部未断言」。
4. **「`real-judge-A` … 首跑新建」无留档可判**（`VERIFICATION.md:1912`）— `run29.muse.v1.out:2` 已是 `bot-1a28e2bc45f-2`，而 `findOrCreate`（脚本 `:82-87`）对已存在 bot 也回同一个 id，从留档区分不了是 v1 的 setup 新建还是更早就有。
5. **「三相位在真站均 attempt 1 一次过」把子项目也包进去了**（`VERIFICATION.md:1933`）— 绿跑对父项目 `in/out/sg` 有 `["done",1,""]`（`run29.muse.out:24`），但子项目从未被 `inspect` 过（脚本头注释 `:16` 自己写了子侧不调 `graph_state`），子项目 `in` / `bot` 的 attempt 与终态只有 `node.subgraph` 的 `completed=true` 与父 `out` 文本间接支撑。
6. **「`bot_pool` 仍串行（两号合计约 22–44 s）」是源码事实 + 耗时推断，不是本轮测量**（`VERIFICATION.md:1933`）— 「串行」来自 `executor.rs:1099` 的文档注释（`Workers run **sequentially**`），而 22–44 s 是 pool **相位** elapsed（44011 / 22034 / 23043 ms，v1 / v2 / 末跑，含 `in` / `out` 节点开销），不是两号各自的耗时之和；本轮没有逐节点时间戳可证串行。句式改「按 `executor.rs:1099` 注释仍串行；本轮 pool 相位 elapsed 22–44 s」。
7. **两份留档 `.out` 尾部有重复/拼接残迹**（`run29.muse.out:31-37`、`run29.muse.v2.out:31-32`）— `run29.muse.out` 第 31 行起是 `:24-30` 的残缺重复（起于半行的 `ne",1,""],"out"…`，并再次出现 `ASSERTIONS all passed` / `EXIT 0`），v2 尾部同样多出 `k got artifacts: […]` / `EXIT 1` 残行。原因是脚本同时 `process.stdout.write` 与 `fs.appendFileSync(outPath)`（`:36-41`），若调用时又做了 stdout 重定向，两个写者会重叠写同一文件。有效内容仍在前 30 行、自洽，不影响结论，但留档文件不算干净，建议以后只写一份。
8. **脚本头注释与改后的断言矛盾**（`run29_real_stage_nodes.mjs:20` vs `:321`）— 注释还写「子项目目录前后 sha256 一致且**无 artifacts/**」，而断言已改成允许裸 `artifacts/` 目录（`VERIFICATION.md:1918` 也写 `artifacts/` 是建项目时就有的空目录）。改脚本漏改注释。
9. **引用的 JSON 非逐字**（`VERIFICATION.md:1917`）— `runs.judge.output = {"choice":1,"judge":…,"out":…,"score":0,"scores":[{A, choice 1, score 0},…],"keywords":…}` 重排了键序（`run29.muse.out:15` 实际是 `choice/judge/keywords/out/score/scores`），`scores` 简写成 `{A, …}`（实际每项带 `botId`）；值全对，属转述而非原文。

### 其它核查结果（相符，无问题）

- `run29.muse.out:29-30`（有效部分末）确有 `ASSERTIONS all passed` / `EXIT 0`；三份 `.out` 与 `VERIFICATION.md:1916-1926` 的耗时、项目 ID、dispatches、artifacts、runs 值逐项一致。
- `VERIFICATION.md:1910` 的号名 `wendy` / `haha` 是历史既有叫法；脚本按 `muse-A` / `muse-B` 取名并校验 `url.startsWith("https://muse.ai")`（`:72-73`），与文档一致。
- pool / judge / subgraph 三个相位的图结构、`criteria` 字面（`更简洁、更贴合指令（只回一行 JUDGE-OK）的候选更好`）、`botIds`、`judgeBotId`、子项目 sink 改 `bot_chat` 都与 `VERIFICATION.md:1916-1918` 和留档吻合。
- 文档「子项目 sink 决定 subgraph 转发值：`output_file` sink → `{}`；数据节点 sink → 其 `out`」与源码 `executor.rs:576` / subgraph 转发逻辑一致。
- 缺口长行 `VERIFICATION.md:1938` 追加句的其余数字（23043 / 29233 / 12305 / choice 1 / `POOL-OK` / `JUDGE-OK` / `SUB-OK`）与正文、留档一致；仅「`output_file` sink 时 subgraph 转发 `{}`」属首跑未留档观察（见中 1）。
- 我全程只读：未修改仓库其它文件、未 commit/push、未重编壳、未杀进程；唯一写入是本 `REVIEW.md` 的 rev44 节。

### 主线程处理（rev44 之后，commit 前）

rev44 判 REVISIONS_REQUIRED（高 0 / 中 2 / 低 9）。两条中项都处理了（中 2 改为加强脚本断言并整轮重跑，末次绿跑就是加固后的那一次），低 1–9 逐条：

- **中 1（首跑段第 1、4 条挂的留档里没有这两条证据）** — 已改文档：第 1 条改成「`run29.muse.v1.out` 只留到 subgraph `project_start` 那一行（子 `inspect` 抛 `TypeError` 崩出，没走到 FAILURES 汇总）；首版断言全错是二跑改对后由 `.v2.out` 的 1 红与 `.v3.out` 全绿对照出来的，首版脚本已被覆盖未留档」；第 4 条改成「证据是盘上 `proj-1a28e2cfe58-6/artifacts/out-1.md` 内容就是 `{}`（`.v1.out` 本身没打印它）+ `executor.rs` `OutputFile` 返回 `{}`」；README 段不再引用首跑留档当证据。
- **中 2（子目录两条断言缺非空守卫，目录缺失时恒真）** — 已改脚本并重跑：新增 `sg-child-snap-nonempty`（前后快照都必须含 `project.json`），`sg-child-disk` / `sg-child-no-artifacts` 排在其后；另按低 2 / 低 3 加标记断言（`POOL-OK` / `JUDGE-OK` / `SUB-OK`）、attempt 必须为 1（pool 三节点、judge 四节点、父三节点）、`sg dispatches >= 2`、`node.subgraph` 文本必须含 `completed=true` / `failed=false` / `cancelled=false`。加固后重跑全绿（`run29.muse.out`，31 行）：pool `proj-1a28e396da4-f` 27572 ms、judge `proj-1a28e39d990-10` 37719 ms、subgraph 父 `proj-1a28e3a6d29-12` 11732 ms / 子 `proj-1a28e3a6d1f-11`，子快照 `{"artifacts/":"dir","project.json":"5bb12f689a618f00:969"}`；文档数字已全部换成这一次，前一绿跑（断言未加固）留档 `run29.muse.v3.out`（23043 / 29233 / 12305 ms）并在文档里注明。
- **低 1（「sha256 一致 / byte-identical」措辞夸大）** — 已改文档：写成「16 位 sha256 前缀 + 字节数快照一致」，README 改成 `project.json` 16-hex sha256 prefix + size。
- **低 2（断言只查非空 / ≥1）** — 已改脚本（同中 2）：文本含标记、attempt == 1、`dispatches >= 2`。
- **低 3（`node.subgraph` 事件括号细节未留档、`failed=false cancelled=false` 未断言）** — 已改脚本：事件原文进日志（末次 `run29.muse.out` 有 `["node.subgraph","sg","project proj-1a28e3a6d1f-11: 2 dispatch(es), completed=true failed=false cancelled=false"]`），断言同时钉 `completed=true` / `failed=false` / `cancelled=false`。
- **低 4（「`real-judge-A` 首跑新建」无从判定）** — 已改文档：删「首跑新建」，写「脚本 `findOrCreate` 按名字复用，首跑是否新建无留档证据」。
- **低 5（「三相位均 attempt 1 一次过」含子项目，子 attempt 未观测）** — 已改文档：写明「子项目从未单独跑 → 从未对它调 `project_graph_state`，子 attempt 未观测」；pool / judge / 父项目各节点 attempt 1 现在由断言钉住。
- **低 6（「`bot_pool` 仍串行（两号合计 22–44 s）」是注释 + 推断）** — 已改文档：写「串行来自 `executor.rs` `run_pool` 注释，本轮只观测到相位总耗时（22034 / 23043 / 27572 / 44011 ms 四跑），没测同时发对照」。
- **低 7（`.out` 尾部重复 / 拼接残行）** — 已改：根因是脚本自己 `appendFileSync` 写 `run29.<tag>.out` 而命令又 `| tee` 同一个文件；末次跑不再 tee，`run29.muse.out` 31 行无重复（文档已注明 v2 / v3 有重复尾行）；脚本头加一行使用注意。
- **低 8（脚本头注释 `:20` 与改后断言矛盾）** — 已改注释：改成「除建项目即有的空目录 artifacts/ 外无任何 artifact 文件」。
- **低 9（引用的 judge JSON 非逐字）** — 已改文档：`runs.judge.output` 逐字照抄 `run29.muse.out`（键序 `choice/judge/keywords/out/score/scores`，`scores` 全字段），README 改为字段摘要不再冒充逐字。

本轮仓库改动仍是 3 份纯文档（`VERIFICATION.md` 1940 → 1972 行 `+33 −1`、`rust/README.md` 1502 → 1533 行 `+33 −2`、`REVIEW.md` 追加 rev44 + 本段），源码零改动、壳未重编（build 32，PID 32372，CDP 53005）；加固后的 run29 在真站上全绿。

## § rev45 — P8.28 第三十轮（文档轮）独立审议

### 结论

**REVISIONS_REQUIRED**（高 0 / 中 1 / 低 2）。本轮只改两份文档，数字、行尾、旧段保留与 README 的 `Launch note` / `### Next (P7+)` 替换都核对通过；但文档把「两次都证明…靠自身 `navigate` 回到 `https://muse.ai/`」与「黑障期 5 s 间隔那次重载」写成已证事实，脚本和代理日志里没有 `navigate` 计数、也无法与 Chromium 自身的失败重试区分（6 s 跑的时间关系还反证了「5 s reload 后再由 `navigate` 回站」这一因果链），属于把推断写成已验证，需要改成观察口径。

### 发现表

| 严重度 | 位置 | 事实 | 依据 |
| --- | --- | --- | --- |
| 中 | `VERIFICATION.md:1958-1959`、`VERIFICATION.md:1964`、`rust/README.md:1382`、`verify-shell/run30b_err_reload_realsite.mjs:11-12` | 文档写「`run30b.errreal6.out` … 间隔 5053 ms —— 黑障期 5 s 间隔那次重载在仍不可达时又落了一张错误页」「两次都证明…在代理恢复可达后靠自身 `navigate` 回到 `https://muse.ai/`」，README 写「the 5 s reload lands on another error doc while still blackholed」，脚本头注释写「切 forward 之前 ≥2 个错误文档（证明黑障期重载确实发生了，不是 Chromium 自己的 30 s 退避重试）」。实际脚本断言（`:174-179`）只检查 `waitRes===true`、`waitAt<=timeout+5 s`、`errDocs>=1`、`errBeforeFlip>=2`、末采样、代理 `blackholed>=1 && forwarded>=1`，**没有任何 `navigate` 计数或调用观测**；`VERIFICATION.md:1964` 自己也承认「没给 navigate 单独计数」。6 s 跑的 `origin` 差：错误文档 1797685470609 → 1797685475621（差 5012 ms），https 文档 1797685476644 距第二个错误文档只有 1023 ms（距 proxy 日志 `run30.proxy.log:101` 的 `mode → forward` 1797685475910 只有 744 ms），且代理日志里 5 s 间隔的 CONNECT 串（`:92-94` 的 1797685470602-0614 到 `:98-100` 的 1797685475617-5625，间隔 5003 ms）与 Chromium 自身 5 s 退避重试（P8.26 已记 1 s / 5 s / 30 s）完全同形；P8.26 已记「错误页每次失败导航都是新文档（origin 变）」，所以 `errBeforeFlip>=2` 不能排除纯 Chromium 重试，也不能证明第二个错误文档来自 shell 的 5 s reload。文档把「这条错误文档来自哪次重载 / 最终恢复由 `wait_for_composer` 的 `navigate` 触发」写成事实，证据只到「观察到了 ≥2 个错误文档并最终恢复、`wait` 返回 true」。改法：主结论改成「观察到恢复 + 黑障期出现 ≥2 个错误文档；恢复由 shell 的 `navigate` 还是 Chromium 自身重试无法从本轮留档区分（未记录 navigate 次数）」，删「两次都证明…靠自身 navigate」，README 括号里的因果改成推断（与同段末尾「error-doc count is not a navigate count」一致），脚本头注释的「证明…不是 Chromium 自己…」改成「只保证黑障期至少有第二个错误文档（来源不区分）」。 |
| 低 | `VERIFICATION.md:1942`、`verify-shell/builds.log:11` | 「重启后 PID 39720、主 CDP 62951，重启前 PID 37244、主 CDP 58402」中的两个 PID 只在主代理自写的 `builds.log` 第 11 行出现；`run30.cold.out:1` 写 `main cdp: 58402 pid arg n/a`，`run30b.errreal.out:1` / `run30b.errreal6.out:1` 只有 `main cdp: 62951`，脚本不记录壳 PID，原始留档无法独立复核 PID。CDP 58402 / 62951 可复核。改法：删 PID 或注明「PID 取自 `builds.log` 启动记录，`.out` 未记录 PID」。 |
| 低 | `rust/README.md:1374`、`VERIFICATION.md:1946` | 写冷启动 `theater_wait_composer` 用「120 s budget / `timeoutMs: 120000`」，但 `run30.cold.out` 不打印实传 `timeoutMs`，留档只能证明脚本默认参数是 `120000`（`run30_cold_real_site.mjs:26`），无法证明实际调用传了这个值。改法：写「脚本默认 timeoutMs=120000（`.out` 未打印实参）」。 |

### 对自审的复核

- **数字核对（通过）**：`run30.cold.out` 与 `VERIFICATION.md:1948-1950`、`rust/README.md:1374-1377` 逐项一致：muse-A 旧 CDP 50463 → 新 CDP 58987，+464 / +585 / +2280 / +3363 / wait true 2687（返回 +3365）/ +3677；muse-B 旧 CDP 51901 → 新 CDP 50881，+413 / +459 / +2459 / +2666 / wait true 2466（返回 +3016）/ +3293；`errorDocs=0`、muse-B `evalErrs=1`、`final sample null` 的 v1 留档 `run30.cold.v1.out:4-9` 也一致。
- **B 段数字核对（通过，除因果措辞）**：`run30b.errreal.out:5-19` 的 `+653 / +770 / +982（gap 212）/ +4024 / +6520 / +6939 / +7174 / wait true +7101 / blackholed 9 / forwarded 23 / connects 39`、`origin 1797685431318 / 1797685431547 / 1797685436571` 与文档一致；`run30b.errreal6.out:5-19` 的 `+733 / +5786（gaps 5053）/ +6002 / +10829 / +19218 / wait true +19271 / evalErrs=2 / blackholed 21 / forwarded 40 / connects 71`、`origin 1797685470609 / 1797685475621 / 1797685476644` 与文档一致。
- **自审「已验证 vs 观察」口径**：A 段、代理配置、脚本存在性与参数、断言列表（`verify-shell/run30b_err_reload_realsite.mjs:174-179` 的六类断言；冷启动 `run30_cold_real_site.mjs:186-188` 的三条断言）都属实；问题只在 B 段把「恢复机制」和「5 s 间隔那次重载」写成已被断言/日志证明（见中 1），自审正文一边写「没给 navigate 单独计数」一边在主结论写「两次都证明…靠自身 navigate」，前后口径不一致。
- **行尾与旧段（通过）**：`VERIFICATION.md` 2001 行全部 CRLF（无裸 LF、无 `\r\r`），`rust/README.md` 1554 行全部 CRLF；diff 仅新增 29 行 / 22 行加 1 行替换，rev44 及之前正文未动；`rust/README.md:1389` 的 `Launch note (this sandbox)` 仍在原位，`### Next (P7+)` 只替换了那一条 bullet（无重复旧句）；`REVIEW.md` 前 2727 行及首行 `<!-- reviewed-by: independent-subagent -->` 未动，本次仅追加本节（LF）。
- **其它一致项**：`verify-shell/proxy_toggle.mjs`、`run30_cold_real_site.v1.bak` 存在；`run30.proxy.log:47` 的 `mode → forward` 与 errreal 的 flip `+4024 ms` 对应、`:101` 与 errreal6 的 `+6002 ms` 对应；`builds.log:11` 追加行存在且未改旧行。

### 独立意见

本轮工程动作本身（真站冷启动观测、4 s/6 s 黑障代理下恢复、文档数字誊写）完成度不低，行尾与旧段保护也干净；唯一实质问题是文档把「观察到恢复」升级成「证明了 `theater_wait_composer` 的 `navigate` 把页面带回来、且中间那次是 5 s reload」，而脚本没有观测 navigate、代理日志显示 Chromium 自己也会在 5 s 处重试并产生新错误文档（P8.26 已记录），6 s 跑的 https `origin` 距第二个错误文档仅 1023 ms，也看不出「第二个错误文档由 5 s reload 产生、然后再重载回站」的链条。建议按中 1 把措辞收回到「观察到 ≥2 个错误文档、wait 最终返回 true、恢复机制未单独观测（navigate 次数未计）」，并同步脚本头注释；两条低项顺手改掉即可 PASS。

### 主线程处理（rev45 之后，commit 前）

rev45 判 REVISIONS_REQUIRED（高 0 / 中 1 / 低 2）。三条都改在文档与仓外脚本里（仓库仍只动 3 份文档，源码零改动、build 32 未重编）：

- **中（因果过度断言）** — 已改文档 + 脚本头注释：`VERIFICATION.md` B 段末条改为只列六条断言 + 新增「**未证的因果**」一段（壳 `win.navigate` 与 Chromium 自身重试没有计数断言；`errreal6` 第二个错误文档 origin …475621 → https 文档 origin …476644 仅 1023 ms，在 +6002 ms 切 forward 后约 0.7 s，不能凭「5 s 间隔」坐实重载是壳发的；「靠自身 navigate 恢复」属推断）；`errreal6` 那条「黑障期 5 s 间隔那次重载…」改为「仍处黑障期时又出现一张新错误文档，触发方未断言」；观察第 2 条补「恢复由壳 navigate 触发属推断」；`rust/README.md` 的 gap 5053 ms 括注改为 `a fresh error doc while still blackholed`，并补一段说明断言范围与推断；`verify-shell/run30b_err_reload_realsite.mjs` 头注释第 11–12 行「证明…不是 Chromium 自己 30 s 退避重试」改为「只证黑障期又出现了新错误文档；不区分由壳 navigate 还是 Chromium 自身重试触发」。
- **低 1（PID 只见于自写 builds.log）** — `VERIFICATION.md` 第三十轮首段补 PID 来源：重启时 `tasklist` 与 builds.log；两份 `.out` 本身不带 PID（`run30.cold.out` 第 1 行 `pid arg n/a`，`run30b.*.out` 只记主 CDP）；rev45 复核当时 `tasklist` 仍见 PID 39720、`DevToolsActivePort` 首行 62951。`verify-shell/builds.log` 第 11 行的 PID 后标注「（tasklist）」。
- **低 2（120 s 未在 .out 打印）** — `VERIFICATION.md` 改为「`theater_wait_composer{accountId, timeoutMs}`（timeoutMs 取脚本默认 `process.argv[4] || 120_000`；`.out` 不打印该实参，只能从脚本默认值确认 120 s）」；`rust/README.md` 改为 `script-default 120 s timeout; the .out does not print the argument`。

改后未重跑（只改注释与文字，断言/产物未动）；行尾复核：`VERIFICATION.md` 2001 行纯 CRLF、`rust/README.md` 1557 行纯 CRLF、`REVIEW.md` 纯 LF、`run30b_err_reload_realsite.mjs` / `builds.log` 纯 LF。仓库改动：`VERIFICATION.md` `+29 -0`、`rust/README.md` `+25 -1`、`REVIEW.md` 追加 rev45 + 本段。

## § rev46 — P8.29 第三十一轮（真站并发 / 取消）独立审议

- 结论：**REVISIONS_REQUIRED**（高 0 / 中 2 / 低 2；主交付 `run31.real31d.out` 三阶段全绿这一事实成立，两条中项是证据出处/归属与留档缺口，改文档即可）
- 审查范围：`git diff`（`fd9e701` 工作区，仅 `VERIFICATION.md` +27 行、`rust/README.md` +30/-1）、仓外 `verify-shell/run31_real_concurrency_cancel.mjs` / `run31.real31.out` / `run31.real31b.out` / `run31.real31c.out` / `run31.real31d.out` / `builds.log:12` / `probe_r31_state.mjs`、磁盘项目目录 `workspace/projects/proj-1a28e77fb06-0`（首跑 P1）/ `proj-1a28e77fb5f-1`（首跑 P2）/ `proj-1a28e81f7ae-a` 等、源码 `executor.rs` / `graph.rs` / `bot_cmds.rs` / `store.rs`。全程只读，未改仓库其它文件、未 commit、未重编壳。

### 发现表

| 严重度 | 位置 | 事实 | 依据 |
| --- | --- | --- | --- |
| 中 | `VERIFICATION.md:1985`、`rust/README.md:1409-1412` | 首跑段落把 `node.retrying "等待「muse-A」回复超时（240s）；发送前气泡 0 个；空快照重拍 2 次"`、`P2 attempt 2 才拿到 CONC-B（约 4 分钟+）`、`muse-A 页面文本「未确认送达」/「仍在发送中」` 写在「首跑日志 `run31.real31.out`」名下，但该 `.out` 一样都没有：`run31.real31.out:7-13`/`:18-24` 两阶段均在 120083/120006 ms 轮询超时，P1/P2/P3/P4 `status=idle disp=0 runs=null out=null`，events 只到 `node.dispatched bot`（4 条）；`:29-37`/`:146-149` P5 同样只到 `node.dispatched botA`，`flag` 留在盘上。`node.retrying` 与 P2 attempt 2 只存在于磁盘项目目录（`proj-1a28e77fb06-0/events.jsonl:5` 有 muse-A 那条原文；`proj-1a28e77fb5f-1/events.jsonl:5` 是 muse-B 的同类事件、`state.json` 有 `bot.attempt=2` 与 `output.out="CONC-B"`），且其事件 `ts` 全是 `1797686557620`（`executor.rs:349` `self.now = input_now(&input)` 把时间钉在步开始，`graph.rs:510-515` 与 `run31` 采样都不能反推时刻，所以「约 4 分钟+」无时间戳可复核）；页面文本「未确认送达」/「仍在发送中」在 `verify-shell` 下除本轮文档与 `builds.log:12` 外无任何留档（`probe_r31_state.mjs:44-52` 只 `console.log` 不落盘）。 | 改法：首跑段落注明「`run31.real31.out` 只到 120 s 截断；其后的 `node.retrying` 与 P2 attempt 2 `CONC-B` 见磁盘 `proj-1a28e77fb06-0` / `proj-1a28e77fb5f-1`」，删掉或在括号里标「未留档」的页面文本与「约 4 分钟+」（README:1410-1412 同步）。 |
| 中 | `VERIFICATION.md:1986` | `real31b` / `real31c` 红因归属写反：文档写「real31b 红在 `A-gap`（…实测 6186 ms…），real31c 红在 `C-botB-not-dispatched`」；实际 `run31.real31b.out:38` 是 `FAILURES ["[C-botB-not-dispatched] node.dispatched seen for botB: [[\"node.dispatched\",\"botB\",\"\",\"\"]]"]`（其 A 段 gap 990 ms 已通过，`:14`），`run31.real31c.out:38` 才是 `FAILURES ["[A-gap] 异号两项目完成时刻差 6186 ms (> 3000: 不像并行)"]`。数字本身（990 / 6186 / 11607 / 12532 / 23334 / 22665）与两份 `.out` 逐项一致，错的是哪次红在哪条断言。 | 改法：对调两个文件名（可选注明 `A-gap` 与 `C-botB-not-dispatched` 是旧断言，现脚本已改为 `B-gap` / `AB-contrast` 与「无 `node.completed botB` / 无 `botB-1.md`」）。`README.md:1413-1415` 未做归属，不受影响。 |
| 低 | `VERIFICATION.md:1975` | 「`project_cancel` 立即返回 `{"ok":true,"status":"idle"}`（步在跑时只落 `cancel.flag`，不建第二个 Executor）」——挂旗与不跑第二步属实，但 `bot_cmds.rs:1164-1176` 在 `is_running` 分支会走 `disk_report`，而 `:1169` 正是 `let exec = Executor::new(store.clone(), project, bots);` 再 `report_of` / `emit_report`（`store.rs:109` 注释也写 `project_cancel` 是「a *different* command with its own `Executor`」），「不建第二个 Executor」字面与源码不符。 | 改成「步在跑时只落 `cancel.flag`，并用一个临时 `Executor` 读盘算报告 `emit_report`，不执行第二步」。 |
| 低 | `VERIFICATION.md:1971`、`VERIFICATION.md:1994`、`rust/README.md:1393` | 壳 PID 9568 只在主代理自写的 `verify-shell/builds.log:12`（及同轮文档）出现；`.out` 侧 `run31.real31d.out:1` 只有 `main cdp: 65043`（脚本不打印壳 PID），CDP 65043 可复核，PID 9568 需注明来源或删。同句里的 `mock 8765 / 8798 / 8799`、`proxy_toggle 8795/8895` 监听状态本轮也没有对应留档文件。 | 承 rev45 低 1 口径：PID 后标注「取自 `builds.log` / `tasklist`，`.out` 不记录 PID」，端口那半句注明「当前进程状态，无留档」。 |

### 对自审的复核

- **数字/ID 逐项核对（通过）**：`run31.real31d.out` 与 `VERIFICATION.md:1973-1975`、`rust/README.md:1396-1412` 全对——阶段 A `proj-1a28e81f7ae-a` 11101 / `proj-1a28e81f7b9-b` 11490、gap 389、total 11490，`out="CONC-A"/"CONC-B"`，arts `["out-1.md","bot-1.md"]`，runs 全 `done` attempt 1（`:8-14`）；阶段 B `proj-1a28e822b81-c` 14473 / `proj-1a28e822b90-d` 26129、gap 11656、total 26129，`CONC-C`/`CONC-D`（`:19-25`）；阶段 C `proj-1a28e8291dc-e`，`before cancel (+1209 ms)` events 到 `node.dispatched:botA`、`state.json=false flag=false`、`project_cancel at +1210 → {"ok":true,"status":"idle"}`、`flagSeenAt=1473`、`botADoneAt=10723`、`terminal at +10726 → status=cancelled dispatches=3`、`runs.in/botA done attempt 1`、`botB cancelled attempt 1`、`out cancelled attempt 0`、flags `{started:true,completed:false,failed:false,cancelled:true,paused:false}`、`arts=["botA-1.md"] out=null`、events 末尾 `node.completed botA → node.dispatched botB → project.cancelled "2 node(s) stopped"`、promise 以 `status=cancelled` resolve（`:29-36`）。`real31b/real31c` 的异号 doneA/doneB 15036/16026（990/16026）、10180/16366（6186/16366），同号 gap 11607/12532、total 23334/22665，C 段 `+1205 → +14683`（flag 1481）与 `+1698 → +10150`（flag 1965）与文档一致（仅归属写反，见中 2）。`builds.log:12` 追加行数字与 `real31d` 一致。
- **脚本断言与文档描述（通过）**：`run31_real_concurrency_cancel.mjs:147-172` 的 A/B 断言（status/out 文本/各节点 attempt 1 done/`B-gap>=4000`/`AB-contrast` 双对照 ≥3000）与 `:193-232` 的 C 断言（盘面 in-flight、flag 观测与清除、botA 晚于取消、终态 cancelled、runs 状态、无 `out-1.md`、`project.cancelled` 存在且文本含 `2 node(s) stopped`、**无 `node.completed botB`、无 `botB-1.md`**）与文档 1977-1981/1986 描述一致；脚本已无「无 `node.dispatched botB`」「异号 gap ≤ 3000」断言，与「断言改查…不是『无 `node.dispatched botB`』」自洽。脚本自写 `.out`（`:20-25`）且对 stdout 也写一份，四份 `.out` 无相邻重复行（无 tee 双写），行尾均 LF，末两行 `ASSERTIONS all passed` / `EXIT 0`（real31d）或 `FAILURES …` / `EXIT 1`（另三份）。`run31.real31.out` 是旧版脚本产物（含 `C-pre-running` / `C-was-running` 旧断言），不与现脚本冲突，文档未引用其断言名。
- **源码引用（通过，除低 1）**：`executor.rs:495-497` 在 `chain` 里先记 `EmitEvent`、`:502` 才是 `RunNode`、`:511` 是 `if self.poll_cancel() {`，`:360-368` 的 `poll_cancel` 在步中读到 flag 后清旗并按 `GraphInput::Cancel` 落事件；`graph.rs:510-515` 把 `node.dispatched` 排成 `EmitEvent` 在 `RunNode` 之前；`executor.rs:342-348`（`advance` 末尾）才 `save_state()`，即 `state.json` 只在步结束写，支持「步中 `get_project().status` 是上一次落盘值 `idle`」。`account_turn_lock`（`bot_cmds.rs:1000`）确实存在且 `theater_cmds.rs:307/368` 的 `broadcast_prompt` / `handoff_conversation` 不用它，与「不走这把锁」一致。
- **「已验证 vs 观察」口径**：异号「并行」只写成耗时对照并明说「**不是**服务端发送时间戳」「异号 gap 0.39–6.19 s 不稳，不能当并行判据」（`VERIFICATION.md:1990`、`README.md:1415-1417`）——口径合格；代理壳首跑的因果写成「没有单独定位是 CONNECT 隧道还是站点当时状态」（`:1985`）——无过度断言，仅证据出处与页面文本留档有问题（见中 1）。
- **行尾与旧段（通过）**：`VERIFICATION.md` 2028 行全部 CRLF（`crlf=lf=2028`，无裸 LF、无 `\r\r`），`rust/README.md` 1585 行全部 CRLF；diff 仅 `VERIFICATION.md` 单 hunk `+27`（新段 1969-1995，紧贴 `### 未验证 / 已知缺口（真壳后）` 之前）、`rust/README.md` `+30/-1`（新段 1392-1418 + `:1438` 的 `### Next (P7+)` 该条替换）；`Launch note (this sandbox)` 仍只在 `:1420` 出现一次且在三十一轮段之后；旧句 `still unrun on the live site: concurrency / cancel.` 无残留、无重复 bullet；`REVIEW.md` 原 2763 行与首行 `<!-- reviewed-by: independent-subagent -->` 未动，本节为 LF 追加。
- **其它**：`probe_r31_state.mjs` 存在；磁盘 `proj-1a28e8291dc-e/artifacts/` 只有 `botA-1.md`，`proj-1a28e8291dc-e/events.jsonl` 末尾三条与 `real31d` 一致；首跑 `proj-1a28e7ba5db-4` 仍留 `cancel.flag`（首跑未清，文档未提，不影响本轮结论）。

### 独立意见

工程动作本身可信：真站三阶段（异号同 tick / 同号同 tick / 步中取消）在 build 32 无代理壳下确实跑通，阶段 C 的盘面证据、事件顺序与 `executor.rs:511` 的检查点语义完全对得上，断言已按实测形状收紧到「无 `node.completed botB` / 无 `botB-1.md` / 文本 `2 node(s) stopped`」，对「并行」与「代理壳失败因果」两处也都主动写明了推断边界，这是本轮做得好的地方。必须改的是两处事实性归属：首跑段落把只存在于项目目录（甚至完全没留档）的细节挂在 `run31.real31.out` 名下，以及 `real31b`/`real31c` 红因对调——两者都是「引用文件与所写内容不符」，会让人按文件名复核时对不上账。加上「不建第二个 Executor」与源码不符、PID 9568 只见自写 `builds.log` 两条低项，按发现表改完文档即 PASS，不影响 `real31d` 全绿结论。

### 主线程处理（rev46 之后，commit 前）

- **中 1（首跑段落归属）**：`VERIFICATION.md` 首跑条目与 `rust/README.md` 已改写——`run31.real31.out` 只写它真有的（120 s 轮询截断、`status=idle disp=0 runs=null out=null`、events 只到 `node.dispatched bot` / P5 只到 `node.dispatched botA`、flag 留盘）；`node.retrying`（muse-A/muse-B 各一条）与 P2 `attempt: 2` / `out="CONC-B"` 改挂在磁盘 `proj-1a28e77fb06-0/events.jsonl:5`、`proj-1a28e77fb5f-1/events.jsonl:5` + `state.json` 名下，并写明「约 4 分钟+」只能由 state.json mtime 21:27:16（比 `project.started` ts 1797686557620 晚约 278.7 s）粗算、步内事件 `ts` 被钉在步开始（`executor.rs:349`）无时间戳可复核；页面文本「未确认送达」/「仍在发送中」标注来自 `probe_r31_state.mjs` 探针、未落 `.out` 档。（已复核盘面原文：P1 events 第 5 条 muse-A 原文、P2 events 第 5 条 muse-B 原文 + 第 6 条 `bot-2.md`、state.json `attempt: 2` / `out: "CONC-B"`、mtime 21:26:40 / 21:27:16.341。）
- **中 2（红跑归属对调）**：`VERIFICATION.md` 改为 `run31.real31b.out:38` 红在 `C-botB-not-dispatched`（其 A 段 gap 990 ms 已过）、`run31.real31c.out:38` 红在 `A-gap`（实测 6186 ms）；`rust/README.md` 同步写明 `real31b` → `C-botB-not-dispatched`、`real31c` → `A-gap 6186 ms`。（已复核两份 `.out:38` 原文。）
- **低 1（Executor 措辞）**：两处改为「步在跑时只落 `cancel.flag`，并用一个临时 `Executor`（`bot_cmds.rs:1169` 的 `disk_report`）读盘算报告 `emit_report`，不执行第二步」（README 同义），不再写「不建第二个 Executor」。
- **低 2（PID/监听来源）**：`VERIFICATION.md` 三处与 `rust/README.md` 一处给 PID 9568 标「取自 `tasklist //FI "PID eq 9568"`，`.out` 不记壳 PID」，主 CDP 65043 标 `run31.real31d.out:1`；遗留进程条的 mock 8765/8798/8799 与 `proxy_toggle` 8795/8895 注明取自本轮 `netstat -ano` LISTENING 行（PID 9108 / 13540 / 34932 / 34772）、属当前进程状态、本轮无单独留档文件。（本轮已重跑 `tasklist` / `netstat -ano` 复核：9568 活、五个端口均 LISTENING。）
- **行尾**：改后 `VERIFICATION.md` 2028 行全 CRLF（`crlf=lf=2028`）、`rust/README.md` 1594 行全 CRLF（`crlf=lf=1594`，无裸 LF、无 `\r\r`）；修改脚本 `verify-shell/w31_rev46_fix.py`。

## § rev47 — P8.31 第三十三轮（账号卡片恢复原仓库账号设置）独立审议

### 独立审议（P8.31 rev1）

- 结论：**REVISIONS_REQUIRED**（高 0 / 中 2 / 低 5；克隆校验写回、create 默认值、前端编辑/新建表单与 169 smoke / 11 runtime / 真壳链路主体都成立，中项是「色板声称搬自 tokens.ts 实际不是」与「spec_restart 关窗失败/竞态时静默复用旧窗，真壳证据只到账本」；其余为低项，改完即可 PASS）
- 审查范围：`git diff`（工作区 10 个文件，`+499 −44`：`account.rs`、`accounts_store.rs`、`runtime_flow.rs`、`main.rs`、`ui/{index.html,style.css,app.js}`、`ui_smoke.mjs`、`VERIFICATION.md`、`rust/README.md`）、仓外 `verify-shell/{run_p831.mjs,p831_real.out,p831_accounts.backup.json,shots-release/06-account-settings.png,builds.log,DevToolsActivePort?}`、真机 `%APPDATA%/com.musedesk.rust/accounts.json` 与 `accounts/`、`%LOCALAPPDATA%/com.musedesk.rust/EBWebView/DevToolsActivePort`、Electron 原仓库 `src/types.ts` / `src/theme/tokens.ts` / `src/components/{Sidebar,AccountModal}.tsx` / `src/components/DefaultMuseAvatar.tsx`。全程只读（跑测试只写 `target/` 与临时目录），未改仓库其它文件、未 commit；唯一写入是本 `REVIEW.md`（追加本节 + 在第 1 行后插入一行 `<!-- rev: p8.31-account-settings -->`，首行标记原文未动，仍纯 LF）。

### 发现表

| 严重度 | 位置 | 事实 | 依据 |
| --- | --- | --- | --- |
| 中 | `rust/apps/desktop/ui/app.js:52-58`、`rust/apps/desktop/ui/index.html:45-52`、`rust/README.md:1435-1436` | 色板只对齐了 8 个 key，**hex 与中文标签都不是原仓库的**：`app.js:52-58` 注释写「Portrait swatches ported from the Electron app (`src/theme/tokens.ts`)」，实际 `iris #6b5bd2 / rose #c2566f / sage #2f5d46 / amber #c28a2c / sky #4f86b8 / plum #84557c / coral #cf6f55 / slate #6a7480`，只有 `sage` 与 `src/theme/tokens.ts:46-99` 一致（`iris #3A4FA0`、`rose #A8424A`、`amber #C8641E`、`sky #386C82`、`plum #6B4E71`、`coral #B85A42`、`slate #5B656E`）；`index.html:45-52` 标签写「鸢尾/玫瑰/鼠尾草/琥珀/天际/梅子/珊瑚/石板」，tokens.ts 的 `label` 是「深海青/胭脂红/青苔绿/赭石棕/霁青蓝/暮桑紫/赤陶橘/松烟灰」，7/8 不同。README 写 `colours are limited to the eight Electron swatches` 也只对 key 成立。 | 改法（二选一）：按 `src/theme/tokens.ts:46-99` 逐色抄 hex + label 进 `ACCENT_HEX` 与 `<select>`；或把 `app.js:52-54` 注释改成「Rust 壳自有色板」，README 不再称 Electron swatches。 |
| 中 | `rust/apps/desktop/src/main.rs:232-241`、`rust/apps/desktop/src/main.rs:113-115`、`VERIFICATION.md:2019`、`rust/README.md:1438-1440` | `spec_restart` 分支 `let _ = win.close();` 吞掉关窗错误，随后**无条件** `hibernated.insert` / 清 active / save；而 `ensure_account_window` 对已存在窗口无条件 `return Ok(existing)`，不比对 spec。若 `close()` 失败或 `activate_account` 抢在窗口销毁前跑到，状态显示该号已休眠，但下次激活复用旧窗（旧 UA/代理），UA/代理变更永不生效且无任何报错。真壳留档 `ua-restart` 的 `hibernated:true / active:null / cardHibernated:true` 全来自这份账本，证明不了窗口真关了，更证明不了「下次唤醒按新 spec 重建」（`run_p831.mjs` 在 UA 改动后没有再 `activate_account`，也没读新窗的 `navigator.userAgent`）。 | 改法：`close()` 失败时返回 Err（或改 `destroy()`，失败时不要写 `hibernated`）；`ensure_account_window` 对 existing 窗口比对 account 的有效 UA/代理（或加 `pending_rebuild` 集合，命中则先关再建）；真壳脚本补「UA 改 chrome/custom → activate → 在账号窗内读 `navigator.userAgent`（或窗口列表）」，否则在 `VERIFICATION.md:2027` 缺口列表写明重建路径未验。 |
| 低 | `rust/crates/musedesk-runtime/src/accounts_store.rs:108-111` vs `:151-153` | `create_account` 取 `draft.color` 只过滤空白不 trim（`" rose "` 原样进 `Account`，被 `validate_account` 拒成 `unknown color:  rose `）；`update_account` 则先 `trim()` 再校验，同一字段两条路径口径不一致（其它字符串字段 create/update 都不 trim，属既有问题，但 group 本轮已改 trim，更显得 color 口径不齐）。 | 改法：create 与 update 统一 `let c = c.trim(); if c.is_empty() { "sage" } else { c }`，并补一条 `d.color = Some(" rose ")` 的 runtime 单测。 |
| 低 | `rust/apps/desktop/ui/style.css:301` | `git diff --check` 非空：`rust/apps/desktop/ui/style.css:301: trailing whitespace.`（`.account-item .acct-avatar { … }` 闭括号后多一个空格）。前几轮 VERIFICATION 都以「`git diff --check` 无输出」收口。 | 改法：删行尾空格。 |
| 低 | `VERIFICATION.md:2006-2023`、`rust/README.md:1429-1452` | 有几处未验证项没写进「未验证 / 已知缺口」（`VERIFICATION.md:2027`）：(a) `set_zoom` 两处调用都 `let _ =`（`main.rs:144`、`:249`），真壳只核对了 `accounts[].zoomFactor` 字段，WebView2 实际缩放从未观测；(b) UA/代理重建后的首次唤醒未在真壳跑（见中 2）；(c) `muted` 在 Rust 壳没有任何消费方（`rust` 下 `muted` 只出现在 `account.rs` / `accounts_store.rs` 存取与前端徽标，`bot_cmds` / `executor` 的通知不改道），目前只是存字段 + 显示「静音」徽标，与原仓库「静音=不提醒」不等价；(d) `pinned` 阻止自动休眠本轮真壳没有重跑（只有 `runtime_flow` 的 `hibernation_picks_lru_skipping_pinned_and_active`）。 | 改法：在 `VERIFICATION.md` 第三十三轮「验证」或缺口列表各写明一句（README 同步 `set_zoom` 与重建未观测）。 |
| 低 | `VERIFICATION.md:2019`、`rust/README.md:1443`、`verify-shell/builds.log` | 真壳 `PID 34048` 只在正文（「取自 `tasklist`」）出现：`p831_real.out` 不含 PID，`verify-shell/builds.log` 也没有本轮（build 33）条目——而该文件抬头写「build 时间 / PID / CDP 留档（rev37 低 6 / rev38 低 5 的惯例补齐，2026-12-19 起）」，前几轮每次都追加。CDP 56640 可复核（当前 `DevToolsActivePort` 首行 56640；release exe mtime 22:44:30 晚于全部改动源码，最新 `app.js` 22:42:29）。 | 改法：`builds.log` 补一行（构建耗时 / PID 34048 / CDP 56640 / `run_p831.mjs` → `p831_real.out`），或文档注明「本轮未追加 builds.log，PID 仅 tasklist 现场读数」。 |
| 低 | `rust/README.md:1429` vs `VERIFICATION.md:2006` | 同一轮中文写「第三十三轮（P8.31）」，英文写 `Thirty-second pass (P8.31 …)`：P8.30（第三十二轮，侧栏折叠）只进了 VERIFICATION、没进 README（`git show 8c989e8 --stat` 无 README），英文序号自此比中文少 1。 | 改法：README 改 `Thirty-third pass`，或在 README 补 P8.30 段保持同序。 |

### 非阻塞观察（NOTE）

| 级别 | 位置 | 事实 |
| --- | --- | --- |
| NOTE | `rust/apps/desktop/src/main.rs:226-228` | `spec_restart` 直接比较 `custom_user_agent` 原文：mode 不是 `custom` 时改这个字段（旧残留值）也会关窗并让活跃号休眠；比较 `resolve_user_agent(mode, custom)` 的有效结果更贴合「UA 变了才重建」。UI 隐藏该输入且回填原值，所以现实路径难触发。 |
| NOTE | `rust/apps/desktop/ui/app.js:79-81` | `avatar.dataset.color = acc.color || "sage"` 取原值而背景走 `accentHex()` 回退，遇到不在 8 色内的旧数据（`AccountStore::load` 不校验）会 `data-color="blue"` 但背景 sage；表单再保存一次会把 color 修成所选值（`fillAccountForm` 已回退 sage）。 |
| NOTE | `rust/apps/desktop/ui/app.js:88-90` vs `src/components/Sidebar.tsx:402` | 副标题 host 取自存储的 `acc.url`，原仓库取 `rt?.currentUrl || acct.url`；账号内被站点重定向或 `navigate` 到别的 host 后本壳副标题仍是建号时的 host。 |
| NOTE | `rust/scripts/ui_smoke.mjs:800-860` | 21 条断言确实钉行为（对照实验 7 红能由代码推出且与 `VERIFICATION.md:2024` 列的 7 条一致），但覆盖有缝：`f-custom-ua` 只查 classList 不查 computed style（`style.css:149-152` 有规则）；`contextmenu` 没断言 `defaultPrevented`（`app.js:147` 有调用）；无 `update_account` 失败时 `form-error` 展示与 `editingAccountId` 保留的断言；假后端 `update_account` 永远返回 `activeAccountId:null`（真后端保持原 active）；「card avatar recolored」与重渲染前的旧 DOM 节点比较背景。 |
| NOTE | `rust/apps/desktop/ui/style.css`（缺 `.pinned` 规则）、`app.js:70-74`、`style.css:355-362` | `render()` 给 `li` 加了 `pinned` 类但无对应 CSS；`.row-actions` 仅 `:hover` 显示，⚙ 按钮键盘不可达（既有行按钮同样问题）。 |

### 核查事实（逐项）

- **克隆→校验→写回（通过）**：`accounts_store.rs:137-182` 先 `position` 取 `idx`，clone 到局部 `account`，逐字段打补丁，`normalize_url(&url)?`、`validate_account(&account)?`、`resolve_proxy(&account.proxy_url)?` 都过才 `book.accounts[idx] = account.clone()`；任一失败提前返回，库内原值不动。`runtime_flow.rs:123-170` 覆盖 create 带全字段、patch 改 color/zoom/muted/清 group、`neon` color 与 `zoom 9.0` 被拒后库内仍 `sky / 0.8`。我实跑 `cargo test --offline -p musedesk-runtime` → `runtime_flow` 11 passed（含 `original_account_settings_survive_create_and_patch`）、`p7_kinds` 13 passed、另一套 26 passed。
- **create 默认值（通过，除低 3）**：`accounts_store.rs:104-124` `pinned→false` / `muted→false` / `zoom_factor→1.0` / `group→trim 后空则 None` / `color` 空则 `sage`。
- **真壳反向校验（通过）**：`p831_real.out` 的 `invalid-color = {"err":"unknown color: neon","colorAfter":"sky"}` 与 `VERIFICATION.md:2025` 一致。
- **`update_account`（`main.rs:200-255`）**：一次加锁内取 `old`/`new`、算 `spec_restart`、存盘、生成 `snap`（`:206-230`）；有窗口时 `spec_restart → close + hibernated + 仅当 active==id 清 active + save + 重算 snap`（`:232-241`），否则 url 变才 `navigate`（`:243-247`）、zoom 变（`> EPSILON`）才 `set_zoom`（`:248-250`）；无窗口（休眠号）什么都不做，下次 `activate_account → ensure_account_window` 建窗后 `set_zoom(account.zoom_factor)`（`:141-144`）。`emit_snapshot` 只发一次，返回 `snap` 与发出的一致。url 只 navigate、UA/代理才重建，与 `view_spec.rs:28-38`（UA/proxy 进 spec，WebView2 环境级参数）方向一致。
- **前端（通过）**：`editingAccountId` 在 `fillAccountForm`（`app.js:1200-1201`）、取消（`:1227-1230`）、成功（`:1264`）三处重置；`+` 走 `openAccountForm(null)`（`:1225`）→ 所有字段显式赋值 + 标题/按钮复位（`:1202-1216`）+ `f-color` 回退 `sage`（`:1206`）+ `f-zoom` 回退 `1`（`:1207`）+ `f-ua` 回退 `auto`（`:1211`）+ `setCustomUaVisibility`（`:1215`）；`f-custom-ua` 显隐由 `f-ua` 的 `change` 驱动（`:1232`），CSS `.account-form .hidden{display:none}` 在 `style.css:149-152`；右键 `ev.preventDefault()`（`:146-149`）；`li.title` 含「右键编辑账号设置」（`:76`）；取消不清表单但下次打开全量回填，不串值；提交失败只写 `form-error`（`:1270-1272`）保留 `editingAccountId` 供重试。`fillAccountForm` 对未知 color 回退 sage、空 UA mode 回退 auto、空 zoom 回退 1。
- **副标题 `note || host`（通过）**：`hostOf`（`app.js:60-62`）与 `Sidebar.tsx:45-51` 同实现；169 条 smoke 全过，无旧断言依赖完整 URL 文本；真壳截图里基线号显示 `muse.ai`、临时号显示「主号备注」。
- **`validate_account` 白名单（通过，附注）**：`account.rs:142-144` 拒非 8 色；当前真 `accounts.json` 两号都是 `sage`，不被拒；`AccountStore::load`（`accounts_store.rs:69-76`）不校验，旧数据里非法 color 能读能显示，但任一次 `update_account` 会因整号校验报 `unknown color`，用户从表单保存（`f-color` 回退 sage）即可自愈——文档未提此点。`ACCENT_COLORS`（`account.rs:5-8`）与 `src/types.ts:1-9` 的 `AccentColorKey` 8 key 完全一致，与 `index.html:44-53` 的 8 个 option 一致。
- **21 条 smoke 断言（通过，见 NOTE）**：diff 内 `ok(` 恰 21 条（`ui_smoke.mjs:803-859`），我实跑 `node rust/scripts/ui_smoke.mjs` → `169 passed, 0 failed, 169 total`。假后端（`:328-347`）create/update 键名与 Rust camelCase（`proxyUrl/customUserAgent/userAgentMode/zoomFactor` 等）一致；对照实验 7 条红名与 extra 值可复算，恢复后 `sha256sum rust/apps/desktop/ui/app.js` = `e41be2b746a9…`，前缀与 `VERIFICATION.md:2024` 一致。
- **真壳留档核对（通过，除低 5/6）**：`p831_real.out` 6 段与 `VERIFICATION.md:2019`、`rust/README.md:1443-1450` 逐项一致（`acct-1a28ec41522-0`、rose/主号备注/工作/置顶|静音|工作、active 不变 zoom 1.5、UA 改 auto+sky+muted:false → active null/hibernated/cardHibernated/徽标「置顶|工作」、edit-form 的 title/sub/zoom=1.5/ua=auto/customHidden=true、cleanup 回 2 号）；我看了 `shots-release/06-account-settings.png`：编辑「P831临时号」表单、颜色天际、缩放 1.5、备注主号备注、分组工作、UA 默认、置顶勾选、静音未勾、自定义 UA 隐藏，卡片 P831临时号 置顶+工作 徽标 + 主号备注副标题 + 灰化头像，与输出一致；真机 `accounts.json` 与 `p831_accounts.backup.json` 字节相同（active `acct-1a28888b60a-1`），`accounts/` 只剩两个真号目录；`DevToolsActivePort` 首行 56640 与文档 CDP 一致；release exe mtime 22:44:30 晚于全部改动源码。
- **行尾（通过）**：`VERIFICATION.md` 2059 行全 CRLF（0 裸 LF），`rust/README.md` 1619 行全 CRLF（0 裸 LF）；`REVIEW.md` 纯 LF；`git diff --check` 仅有 `style.css:301` 一处（见低 4）。
- **我实跑的命令**：`node rust/scripts/ui_smoke.mjs` → 169/169；`cd rust && cargo test --offline -p musedesk-runtime --config 'source.tuna.registry="sparse+https://mirrors.tuna.tsinghua.edu.cn/crates.io-index/"'` → runtime_flow 11 passed（外加 26 + p7_kinds 13 全绿）；`git diff --check` → 1 条 trailing whitespace；`sha256sum rust/apps/desktop/ui/app.js`、`git status --short`（10 个 M，无未跟踪新文件）、读 `p831_real.out` / `run_p831.mjs` / `builds.log` / `DevToolsActivePort` / `accounts.json` / `p831_accounts.backup.json` / `06-account-settings.png`。

### 必须修改项（改完可 PASS）

1. **色板对齐或改口径（中 1）**：`app.js:55-58` 的 `ACCENT_HEX` 与 `index.html:45-52` 的标签按 `src/theme/tokens.ts:46-99` 抄（8 个 hex + 8 个 label），或把 app.js 注释与 README `the eight Electron swatches` 改成自有色板。
2. **`spec_restart` 关窗结果不可吞（中 2）**：`main.rs:232-241` 的 `let _ = win.close();` 改为失败即返回错误（或 `destroy()` 且失败不写 `hibernated`）；`ensure_account_window` 的 existing 分支要比对 spec 或处理 pending rebuild，避免「标了 hibernated 却复用旧窗」；同时要么在真壳补验「改 UA → activate → 新窗 UA 生效」，要么在缺口列表写明未验。
3. **低 3**：`accounts_store.rs:108-111` create 路径 `color.trim()`（空则 sage）+ 单测 `" rose "`。
4. **低 4**：删 `rust/apps/desktop/ui/style.css:301` 行尾空格，让 `git diff --check` 干净。
5. **低 5**：在 `VERIFICATION.md:2027` 缺口列表补 `set_zoom` 实际效果未观测 / UA 重建唤醒未验 / `muted` 无消费方 / `pinned` 真壳未重跑（README 同步一两句）。
6. **低 6**：`builds.log` 补本轮条目或注明 PID 来源仅 `tasklist`。
7. **低 7**：README `Thirty-second pass` 与 VERIFICATION `第三十三轮` 二选一对齐。

### 独立意见

实现主体是干净的：`update_account` 的克隆写回、`spec_restart` 分类（url 就地 navigate、UA/代理重建）、前端编辑/新建共用表单与 `editingAccountId` 生命周期都对得上，169 smoke / 11 runtime / 真壳留档与截图也能逐项复核到原文，`sha256` 与对照实验 7 红的算术都自洽，文档行尾与 HEAD 旧段保护也守住了。真正要动的是两处：一是色板只对齐 key、hex 和中文标签 7/8 都不是 `src/theme/tokens.ts` 的，而注释与 README 声称是「ported from the Electron app / eight Electron swatches」；二是 UA/代理重启这条主卖点在真壳里只观测到账本（`hibernated` 是无条件写入的），代码里 `close()` 的返回值还被丢掉、`ensure_account_window` 又无条件复用旧窗，失败路径下会静默不生效。加上 5 条低项（color trim 口径、`style.css:301` 尾空格、未验项未写缺口、builds.log 未追加、README 轮次序号）逐条改完即可 PASS。

## § rev48 — P8.31 第三十三轮 rev2（rev47 修改复核）独立审议

### 独立审议（P8.31 rev2 增量复核）

- 结论：**PASS**（高 0 / 中 0 / 低 0；NOTE 2）——rev47 的 7 项必须修改全部落地，文档与代码/留档一致；未发现新阻塞或必须修项。
- 审查范围：`git diff`（工作区 11 个文件 `+584 −44`：`REVIEW.md`、`VERIFICATION.md`、`rust/README.md`、`rust/apps/desktop/src/main.rs`、`ui/{app.js,index.html,style.css}`、`musedesk-runtime/src/{account.rs,accounts_store.rs}`、`tests/runtime_flow.rs`、`rust/scripts/ui_smoke.mjs`）、仓外 `verify-shell/{run_p831.mjs,p831_real.out,p831_accounts.backup.json,shots-release/06-account-settings.png,builds.log}`、真机 `%APPDATA%/com.musedesk.rust/accounts.json` 与 `accounts/`、`%LOCALAPPDATA%/com.musedesk.rust/EBWebView/DevToolsActivePort`、`dist/MuseDesk/MuseDesk.exe`、原仓库 `E:/第二电脑/Muse desk/muse-desk/src/{types.ts,theme/tokens.ts}`。全程只读，跑测试只写 `target/` 与临时目录；未改仓库其它文件、未 commit/push；唯一写入为本 `REVIEW.md`（追加本节 + 在第 1 行后插入一行 `<!-- rev: p8.31-account-settings-rev2 -->`，原第 1、2 行标记原文保留，仍纯 LF）。

### rev47 必须修改项 1–7 核查

| # | 严重度 | 位置 | 事实 | 依据 |
| --- | --- | --- | --- | --- |
| 1 | 通过（原中 1） | `rust/apps/desktop/ui/app.js:52-58`、`rust/apps/desktop/ui/index.html:44-53`、`rust/README.md:1435-1436`、`VERIFICATION.md:2014` | 8 色 hex 逐项等于原仓库 `EDITORIAL_SWATCHES`（`sage #2F5D46` / `iris #3A4FA0` / `amber #C8641E` / `rose #A8424A` / `sky #386C82` / `plum #6B4E71` / `coral #B85A42` / `slate #5B656E`，`app.js` 小写同值）；8 个中文标签逐字一致（青苔绿 / 深海青 / 赭石棕 / 胭脂红 / 霁青蓝 / 暮桑紫 / 赤陶橘 / 松烟灰）；注释与 README 「follow `src/theme/tokens.ts`」现为真 | 程序化比对 `label match True`、`hex match lower True`；原仓库 `src/theme/tokens.ts:46-99` |
| 2 | 通过（原中 2） | `rust/apps/desktop/src/main.rs:234-241`、`:243-254`、`:113-115`、`VERIFICATION.md:2060`、`rust/README.md:1440-1442`、`:1455-1458`、`verify-shell/run_p831.mjs:107-114` | `win.close()` 失败 `map_err(...)?` 在写 `next_book` / `hibernated` 之前直接返回 Err；`ensure_account_window` existing 分支保持无条件复用，已在两份文档缺口列表写明未验（并补 `wake-after-ua` 仅账本、未读 `navigator.userAgent` / 未证新窗） | 代码路径核对；`p831_real.out:7` `wake-after-ua = {"active":"acct-1a28ed67c0e-0","hibernated":false,"ua":"auto","zoom":1.5}` 与文档一致 |
| 3 | 通过（原低 3） | `rust/crates/musedesk-runtime/src/accounts_store.rs:108-112`、`:152-154`、`rust/crates/musedesk-runtime/tests/runtime_flow.rs:122-171` | create 路径 `map(trim).filter(!empty).unwrap_or("sage")`；update 同样 trim 后校验（非空 `" rose "` 口径一致；空值差异见 NOTE 1）；新增 `original_account_settings_survive_create_and_patch` 用 `d.color = Some(" rose ")` 断言 `acc.color == "rose"`，并覆盖非法 color/zoom 被拒且库内不变 | 实跑 `cargo test --offline -p musedesk-runtime` → `runtime_flow` 11 passed |
| 4 | 通过（原低 4） | `rust/apps/desktop/ui/style.css:301` | 行尾空格已删；`git diff --check` 无输出、exit 0 | 实跑 `git diff --check` |
| 5 | 通过（原低 5） | `VERIFICATION.md:2060`、`rust/README.md:1454-1460`、`VERIFICATION.md:2019` | 缺口列表补齐 `set_zoom` 返回值丢弃且页面实际缩放未观测、UA 重建唤醒仅账本（`wake-after-ua`）且未读 `navigator.userAgent`/未证新窗、`muted` 无通知消费方、`pinned` 仅单测未在真壳重跑；README 同步同四项 | 文档逐条对代码与留档；`run_p831.mjs` 无 `navigator.userAgent` 读取与 `pinned` 自动休眠调用 |
| 6 | 通过（原低 6） | `verify-shell/builds.log:13` | 已补 build 33 条目，含首编/rev1 重编时间、PID 34048 CDP 56640 → PID 31036 CDP 59461、两轮临时号与截图名 | 实读 `builds.log:13`（13 行，纯 LF） |
| 7 | 通过（原低 7） | `rust/README.md:1429`、`VERIFICATION.md:2006` | README 改为 `Thirty-third pass (P8.31 …)`，与 VERIFICATION「第三十三轮（P8.31）」对齐，文件内无残留 `Thirty-second pass` | grep 确认仅 1 处 `Thirty-third pass` |

### 新发现问题

| 级别 | 位置 | 事实 | 依据 |
| --- | --- | --- | --- |
| NOTE 1 | `rust/README.md:1436`、`VERIFICATION.md:2012`、`accounts_store.rs:108-112` vs `:152-154` | 两份文档写 create `color` trim「like `update_account` does」/「与改号同一口径」；严格说非空 trim 一致，但空/全空白时 create → `sage`、update → `validate_account` 拒 `unknown color:`。属措辞小瑕，不影响 UI（下拉恒非空）或本轮 7 项要求 | 代码逐行对比 |
| NOTE 2 | `VERIFICATION.md:2019`、`verify-shell/builds.log:13`、`dist/MuseDesk/MuseDesk.exe` | 文档/日志记 rev1 重编结束 `23:05:24`；实测 `dist` exe mtime `23:05:29`（`rust/target/release/musedesk-desktop.exe` `23:05:21`），差 5 s，应为编译完成与拷贝到 dist 的计时差；产物与源码顺序仍成立（改动源码 mtime ≤ 23:00:06；`app.js` mtime `23:09:10` 来自对照实验备份/恢复，sha256 `c79ad51d20ff` 与 `verify-shell/app.js.p831.cf.bak` 相同） | `stat` 实测 |

### 实跑命令与结果

- `cd "E:/第二电脑/Muse desk/muse-desk/rust" && node scripts/ui_smoke.mjs` → **169 passed, 0 failed, 169 total**（exit 0），含 21 条 `accounts:` 断言。
- `cd "E:/第二电脑/Muse desk/muse-desk/rust" && cargo test --offline -p musedesk-runtime --config 'source.tuna.registry="sparse+https://mirrors.tuna.tsinghua.edu.cn/crates.io-index/"'` → exit 0：site 1 / 23 / `p3_flow` 13 / `p5_graph_edit` 4 / `p6_pool` 26 / `p7_kinds` 13 / **`runtime_flow` 11 passed**（含新增 `original_account_settings_survive_create_and_patch`）/ doc-tests 0，合计 91 passed。
- `cd "E:/第二电脑/Muse desk/muse-desk" && git diff --check` → 无输出，exit 0。
- 留档/真机核对：`p831_real.out` 8 行（baseline / create `acct-1a28ed67c0e-0` / activate+zoom / ua-restart / invalid-color / edit-form / wake-after-ua / cleanup `n=2`）与 `VERIFICATION.md:2019`、`rust/README.md:1445-1458` 逐项一致；`DevToolsActivePort` 首行 `59461`；`accounts.json` 与 `p831_accounts.backup.json` byte-equal（sha256 `7d89500d9d4f`，active `acct-1a28888b60a-1`）；`accounts/` 仅 `acct-1a28888b5ad-0`、`acct-1a28888b60a-1` 两真号目录；`tasklist //FI "IMAGENAME eq MuseDesk.exe"` → 「没有运行的任务匹配指定标准」无残留；`dist/MuseDesk/MuseDesk.exe` mtime `2026-12-19 23:05:29`。

### 行尾与工作区状态

- `VERIFICATION.md` 2060 行全 CRLF（`crlf=2060, bare_lf=0`）；`rust/README.md` 1629 行全 CRLF（`crlf=1629, bare_lf=0`）；`REVIEW.md` 纯 LF（追加前 2857 行，事后复核仍无 `\r`）。
- 工作区仍为 11 个已修改文件（审查前 `git diff --numstat`：`REVIEW.md` 58/0；本追加后 `REVIEW.md` +100/0、`VERIFICATION.md` 22/0、`README` 35/0、`main.rs` 71/6、`app.js` 93/15、`index.html` 27/1、`style.css` 101/7、`account.rs` 18/0、`accounts_store.rs` 26/15、`runtime_flow.rs` 51/0、`ui_smoke.mjs` 82/0），无未跟踪新文件，未 commit。

### 独立意见

rev47 的 7 项逐条复核通过：色板 hex 与中文标签已与原仓库 `EDITORIAL_SWATCHES` 完全对齐；`update_account` 的关窗失败不再吞错，existing 窗口复用与 UA 重建只在账本验证的边界已在缺口列表和 README 写清；create 的 `color.trim()` 与 `" rose "` 单测落地；`style.css` 尾空格删除后 `git diff --check` 干净；四项未验缺口与 build 33 留档补齐；README 轮次序号对齐。实跑 169 smoke / 91 runtime（runtime_flow 11）/ 真机与留档数据全部对得上，未发现新阻塞。两条 NOTE（空 color 口径措辞、exe mtime 与日志 5 s 差）不影响结论，可 PASS。

## § rev49 — P8.32 第三十四轮（账号侧栏分组筛选条 + 休眠本组 + 拖拽排序）独立审议

### 独立审议（P8.32 全轮）

- 结论：**PASS**（高 0 / 中 0 / 低 0；NOTE 6）——逐项独立复核未发现逻辑偏差、悬空 listener、渲染状态泄漏、CSS 冲突、文档夸大或不实；实跑 183 smoke / runtime 13（全套件全绿）/ `git diff --check` 干净，真壳留档与真机状态全部对得上；无必须修改项。
- 审查范围：`git diff`（工作区 10 个文件 `+482 −6`：`VERIFICATION.md`、`rust/README.md`、`main.rs`、`ui/{app.js,index.html,style.css}`、`musedesk-runtime/src/{accounts_store.rs,hibernate.rs}`、`tests/runtime_flow.rs`、`rust/scripts/ui_smoke.mjs`）；原仓库 `src/components/Sidebar.tsx`、`src/App.tsx:631-639`、`electron/{store.ts:312-327,viewManager.ts:1823-1838,2163-2166}`、`electron/main.ts:466-487`；仓外 `verify-shell/{run_p832.mjs,p832_real.out,p832_accounts.backup.json,shots-release/07-group-filter.png,builds.log,p832_build.log,app.js.p832.cf.bak}`、`dist/MuseDesk/{MuseDesk.exe,README.txt}`、`dist/MuseDesk-0.1.0-win-x64.zip`、`%APPDATA%/com.musedesk.rust/{accounts.json,accounts/}`、`%LOCALAPPDATA%/com.musedesk.rust/EBWebView/DevToolsActivePort`。全程只读仓库，测试/对照实验只在系统临时目录副本里跑；唯一写入为本 `REVIEW.md`（追加本节 + 第 1 行后插入 `<!-- rev: p8.32-sidebar-filter-reorder -->`，原第 1 行及其余标记行原文保留，纯 LF）。

### 发现表

| 严重度 | 位置 | 事实 | 依据 |
| --- | --- | --- | --- |
| 无 | — | 未发现高 / 中 / 低级缺陷、语义偏差或文档不实 | 逐项核查与实跑见下 |

### 非阻塞观察（NOTE）

| 级别 | 位置 | 事实 |
| --- | --- | --- |
| NOTE 1 | `rust/apps/desktop/ui/app.js:80-95` vs `src/components/Sidebar.tsx:105-116` | `effectiveGroupFilter()` 对 `__UNGROUPED__` 与具体组名不对称：选中「未分组」后把最后一个未分组账号改组（或删掉）时，`未分组` chip 消失但 `groupFilter` 仍为 `__UNGROUPED__`，`effectiveFilter` 也保持 `__UNGROUPED__`（不走具体组名的回退分支），列表变空、moon 仍显示、无 chip 高亮，只能点「全部」退出——与原仓库 `effectiveFilter` 的三元表达式完全同构，属忠实移植的既有 quirk，非偏差。 |
| NOTE 2 | `rust/apps/desktop/ui/app.js:258-260` vs `src/components/Sidebar.tsx:265-268` | `dragover` 在 `dragAccountId === acc.id`（拖到自己）时 early-return，不给自己加 `.drag-over`；Electron 的 `onDragOver` 无条件 `setDragOverId(acct.id)`，拖到自己也会描环。仅高亮差异，落点逻辑一致。 |
| NOTE 3 | `rust/apps/desktop/src/main.rs:299-308` vs `electron/viewManager.ts:2163-2166` | `reorder_accounts` 只返回新 snapshot，不 `emit_snapshot`；Electron `viewManager.reorderAccounts` 会 `emitSnapshot()`。当前唯一调用方用返回值直接 `state = …; render()`，无第二窗口/监听方依赖，行为等价；若日后加 `state-changed` 订阅者需注意。 |
| NOTE 4 | `rust/crates/musedesk-runtime/src/hibernate.rs:41-56`、`rust/apps/desktop/src/main.rs:437-463` | 从未唤醒过（不在 `hibernated`、也无窗口）的同组账号会被 `hibernate_group` 记为已休眠并计入页脚；Electron 因 `accountTabs.has(id)` 会跳过它们。该差异（连同 `isGenerating`）已在 `VERIFICATION.md:2085` 与 `rust/README.md:1488-1491` 缺口明确披露，且与既有 `hibernate_inactive` 的模型一致。 |
| NOTE 5 | `rust/crates/musedesk-runtime/tests/runtime_flow.rs:302-303` | 新增测试段落前有连续两个空行（样式小瑕，`git diff --check` 不报）；`hibernate_group_targets` 单测未单独覆盖 `group: Some("  ")` 纯空白账号归入未分组，但实现走 `.trim()` 与 `""` 目标比较，逻辑显然。 |
| NOTE 6 | `VERIFICATION.md:2036`、`verify-shell/builds.log:14`、`dist/MuseDesk/MuseDesk.exe` | 文档记 cargo release 08:11:24 → 08:18:54（`p832_build.log` 的 `Finished in 7m 29s`，两端读数差 7m30s 为秒舍入）；dist exe mtime 08:20:42 晚于编译结束 1m48s（拷贝/打包间隔），zip 内 exe 与 dist exe 哈希一致（`7fcdcd5d4c4c…`），源码修改时间均更早，产物与源码顺序成立。 |

### 核查事实（逐项）

- **`accounts_store.rs::reorder_accounts`（通过）**：`rust/crates/musedesk-runtime/src/accounts_store.rs:186-199` 用 `std::mem::take` 取出 `book.accounts`，按 `ordered_ids` 顺序 `position` + `remove` 排前，未列出的保持相对顺序 `append` 在后，未知/重复 id 因 `position` 返回 `None` 自然忽略，空 slice 不改顺序；与 `electron/store.ts:312-327`（Map 去重、剩余按原序）语义逐条一致。`main.rs:300-308` 在锁内调用后 `store.save` 并返回 `snapshot_of`，`generate_handler!` 第 618 行注册。单测 `reorder_accounts_follows_order_and_appends_unlisted` 覆盖列前/追加/未知/重复/空数组。
- **`hibernate.rs::hibernate_group_targets`（通过，边界见 NOTE 4）**：`rust/crates/musedesk-runtime/src/hibernate.rs:41-56` 对账号 `group.unwrap_or("").trim()` 与 `group.trim()` 比较（`""` 命中未分组），过滤 `!hibernated.contains`、`!pinned`、`Some(id) != active_id`；对应 `electron/viewManager.ts:1823-1838` 的 `acctGroup !== targetGroup` + `!visible.has` + `!pinned` + `!isGenerating` + `accountTabs.has`（后两项差异已披露）。`main.rs:437-463` 锁内取 active、算 victims、写 `hibernated`、存盘、出 snapshot，锁外逐个 `close()`（错误 `let _ =` 与 `hibernate_inactive:397-429` 同款，文档已写明），最后 `emit_snapshot`；不改 `active_account_id`（活跃号被跳过）。`generate_handler!` 第 622 行注册。单测 `hibernate_group_targets_only_same_group_unpinned_non_active` 覆盖 trim 目标、活跃 skipped、已休眠 skipped、置顶 skipped、跨组/未分组/不存在组。
- **UI 筛选条（通过）**：`index.html:80` 在 `#account-list` 上方插入 `#group-filter.group-filter.hidden`；`app.js:66-160` 实现 `groupNamesOf`（按账号顺序去重 trim 非空）、`effectiveGroupFilter`、`visibleAccounts`、`renderGroupFilter`。chips 顺序为 `全部` → 各组 →（有未分组时）`未分组`，`全部`/`未分组` 用 `.plain` 高亮样式，选中具体组或 `未分组` 时追加 `⏾` 按钮（`title="休眠本组后台账号"`，未分组传 `""`，其余传组名），与原仓库 `Sidebar.tsx:99-241` 的 `groupNames` / `hasUngrouped` / `effectiveFilter` / `visibleAccounts` / moon 分支逐条一致；筛选值仅模块变量不落盘，刷新回 `全部`。每次 `render()` 重建 chips 与卡片节点（先 `textContent = ""`），旧监听器随节点回收，无悬空 listener。
- **UI 拖拽排序（通过，样式差异见 NOTE 2）**：`app.js:166-283` 给每张卡 `li.draggable = true`，`dragstart` 记 `dragAccountId` + `.dragging` + `setData`，`dragover` 高亮 `.drag-over` 并清上一张，`dragleave`/`dragend` 清类，`drop` 调 `dropAccountOn(acc.id)`：从 `state.accounts` 完整序列取 `fromIdx/toIdx`，`splice(fromIdx,1)` 再 `splice(toIdx,0,fromId)`，`invoke("reorder_accounts", { orderedIds: ids })` 后 `state = snap` 并 `render()`；筛选视图下顺序仍按完整序列计算，与原仓库 `Sidebar.tsx:122-138` 的 `handleDrop` 完全一致。失败只 `console.error` 并重渲染，状态回退干净。CSS `style.css:255-362` 的 `.group-*` / `.account-item.dragging/.drag-over` 与既有 `.account-item.active/.pinned/.hibernated`、`.node-card.dragging` 无冲突，变量 `--page/--well/--hairline/--secondary/--tertiary/--accent-soft/--ink/--accent` 均有定义。
- **测试（通过）**：`runtime_flow.rs` 新增 2 个测试（11 → 13）；实跑 `cd rust && cargo test --offline -p musedesk-runtime --config 'source.tuna.registry="sparse+https://mirrors.tuna.tsinghua.edu.cn/crates.io-index/"'` → exit 0，lib 1 / p2_parity 23 / p3_flow 13 / p5_graph_edit 4 / p6_pool 26 / p7_kinds 13 / **runtime_flow 13 passed** / doc 0，全部 0 failed，与 `VERIFICATION.md:2038` 的「26 / 23 / 13 / 13 / 4 / 1」逐项对上。
- **smoke（通过）**：`ui_smoke.mjs` 新增 14 条 `accounts:` 断言（+77 行）与假后端 `reorder_accounts` / `hibernate_group`（`db.hibernated` 持久化）；实跑 `cd rust && node scripts/ui_smoke.mjs` → **183 passed, 0 failed, 183 total**（exit 0），14 条新断言全 PASS。三组对照实验我在系统临时目录副本上重做（未动仓库文件）：`visibleAccounts` 改 `return state.accounts;` → 4 红（`group chip filters to that group` / `ungrouped chip filters ungrouped accounts` / `personal chip filters to muse-E` / `vanished group filter falls back to all`，179 passed）；moon invoke 注释掉 → 2 红（`group hibernate of ungrouped passes empty group` / `group hibernate passes the selected group`，181 passed）；`dropAccountOn(acc.id);` 注释掉 → 3 红（`drop invokes reorder_accounts with moved id first` / `cards re-render in the new order` / `drag state cleared after drop`，180 passed），红名与 `VERIFICATION.md:2048-2050` 逐条一致。当前 `app.js` sha256 = `dfdb426591ebec88204e98fe7187e5be52885730ae96445f52ec37bfa1e8c497`，前缀与 `VERIFICATION.md:2048` 一致，且与 `verify-shell/app.js.p832.cf.bak` 相同。
- **真壳留档（通过）**：`verify-shell/p832_real.out` 7 段（baseline / create / filter-work / hibernate-work / filter-ungrouped / drag-reorder / cleanup）与 `VERIFICATION.md:2040`、`rust/README.md:1472-1483` 逐项一致（`acct-1a28888b5ad-0` active、4 个临时号 id、chips `全部|工作|个人|未分组`、hibernate 仅 `acct-1a290d3c703-0` 且 `work2Pinned:false`、未分组筛选 3 张卡、drag order `["P832-无组","muse-A","muse-B","P832-工作1","P832-工作2","P832-个人"]` 且 `dragging/over/cleared` 均 true、cleanup `n=2` active 不变 hibernated []）。`run_p832.mjs:127-137` cleanup 已改为只删 `created.tempIds`（不再含真号），与文档「首跑脚本 bug 已修」相符；历史首跑本身无法从留档重建，但备份恢复结果可验证（见下）。`verify-shell/builds.log:14` build 34 条目含 08:11:24→08:18:54 7m29s、PID 19244/CDP 56519 → PID 26172/CDP 62960；`p832_build.log` 首行 08:11:24、末行 08:18:54、`Finished in 7m 29s`、exit=0；`DevToolsActivePort` 首行 `62960`。
- **真机与产物（通过）**：`$APPDATA/com.musedesk.rust/accounts.json` 与 `verify-shell/p832_accounts.backup.json` `cmp` byte-equal（863 B，sha256 `ffc1f1f1f641…`），2 个真号 `muse-A` / `muse-B`，active `acct-1a28888b5ad-0`；`accounts/` 仅 `acct-1a28888b5ad-0`、`acct-1a28888b60a-1` 两目录；`tasklist //FI "IMAGENAME eq MuseDesk.exe"` → 无运行任务；`dist/MuseDesk/MuseDesk.exe` mtime `2026-12-20 08:20:42`、size `7,939,072`；`dist/MuseDesk/README.txt` 947 B、UTF-8 BOM true、12 行全 CRLF，正文含「分组筛选条（全部 / 各组 / 未分组，选中组可『休眠本组后台账号』）」与「账号卡片可拖拽排序（顺序写回 accounts.json）」；`dist/MuseDesk-0.1.0-win-x64.zip` 含 `MuseDesk/MuseDesk.exe`（与 dist exe sha256 相同 `7fcdcd5d4c4c…`）与 `MuseDesk/README.txt`（与 dist README sha256 相同 `e0f6b5dce796…`）。查看 `shots-release/07-group-filter.png`：筛选条 全部 / 工作(on) / 个人 / 未分组 + 右侧 moon，列表仅 `P832-工作1`（工作徽标）与 `P832-工作2`（置顶+工作徽标），页脚「活跃上限 3 · 已休眠 0 / 6」，与文档描述一致。
- **文档（通过）**：`VERIFICATION.md:2027-2049` 新段与 `rust/README.md:1464-1493` 的改动清单、验证数字（runtime_flow 11→13、smoke 169→183、14 条新断言、对照 4/2/3、7m29s、exe mtime/size、PID/CDP、drag order、cleanup）与代码/日志/留档逐项一致；`VERIFICATION.md:2085` 缺口 bullet 与 README 末段如实列出未验项（筛选仅视图状态、拖拽按完整序列、仅指针拖拽、合成 DragEvent 未做真人录屏、缺 `isGenerating`/未开 tab 判断、未分组 moon 真壳未点、无并发版本号、窄宽度未测），未把未验说成已验。
- **行尾与工作区（通过）**：`git diff --check` 无输出（exit 0）；`node` 统计工作区 `VERIFICATION.md` 2085 行全 CRLF（LF-only=0）、`rust/README.md` 1659 行全 CRLF、`rust/scripts/ui_smoke.mjs` 1048 行全 CRLF；`REVIEW.md` 追加前 2899 行纯 LF（CRLF=0），追加后复核仍纯 LF；`git status --short` 仍只有原 10 个 M 文件 + 本 `REVIEW.md`，无未跟踪新文件，未 commit/push。
- **实跑命令与结果**：
  - `cd rust && node scripts/ui_smoke.mjs` → `183 passed, 0 failed, 183 total`（exit 0）。
  - `cd rust && cargo test --offline -p musedesk-runtime --config 'source.tuna.registry="sparse+https://mirrors.tuna.tsinghua.edu.cn/crates.io-index/"'` → exit 0，全套件 1 / 23 / 13 / 4 / 26 / 13 / 13 + doc 0，0 failed。
  - `git diff --check` → 无输出，exit 0。
  - 对照实验 1/2/3 在 `/tmp` 副本上重跑 → 179/4、181/2、180/3，红名逐条吻合。
  - `cmp`/`sha256sum` 核对 accounts.json 与备份；`ls` 核对 accounts/、dist 产物、verify-shell 留档；`tasklist` 核对无 MuseDesk.exe；node 核对各文件 CRLF/LF 计数与 zip 内文件哈希；查看 `07-group-filter.png`。

### 必须修改项（若有）

无（结论 PASS）。

## rev50：P8.33 账号右键菜单（独立审查）

### 独立审议（P8.33 全轮）

- 结论：**PASS WITH NOTES**（高 0 / 中 0 / 低 0；NOTE 6）——逐项独立复核未发现逻辑缺陷、监听器泄漏、CSS 冲突、产物/数据不符或必须修改的文档不实；实跑 205 smoke、4 组对照 1/1/3/2 红、`git diff --check` 干净，真壳留档、截图、真机数据与产物哈希/大小/时间全部对上；无必须修改项。
- 审查范围：`git diff HEAD`（工作区 7 个 M 文件 `+442 −11`：`VERIFICATION.md`、`rust/README.md`、`rust/apps/desktop/src/main.rs`、`rust/apps/desktop/ui/{app.js,index.html,style.css}`、`rust/scripts/ui_smoke.mjs`）；原仓库 `electron/menu.ts::showAccountContextMenu`、`electron/viewManager.ts::{clearAccountSession,reload,deleteAccount}`、`src/components/Sidebar.tsx:280-288`；仓外 `verify-shell/{p833_build.log,p833_real.out,p833_cf.py,run_p833.mjs,app.js.p833.cf.bak,p833_accounts.backup.json,p832_accounts.backup.json,p832c_accounts.before-p833.json,builds.log,shots-release/08-account-menu.png}`、`dist/MuseDesk/{MuseDesk.exe,README.txt}`、`dist/MuseDesk-0.1.0-win-x64.zip`、`%APPDATA%/com.musedesk.rust/{accounts.json,accounts/}`、`rust/target/release/musedesk-desktop.exe`。全程只读仓库；对照实验只在系统临时目录的最小副本（`scripts/ui_smoke.mjs` + `apps/desktop/ui/*`）上跑并已清理，未改仓库 `app.js`；唯一写入为本 `REVIEW.md`（第 2 行插入 `<!-- rev: p8.33-account-context-menu -->` + 末尾追加本节，纯 LF）。

### 发现表

| 严重度 | 位置 | 事实 | 依据 |
| --- | --- | --- | --- |
| 无 | — | 未发现高 / 中 / 低级缺陷、语义偏差导致的错误行为或必须修改的文档不实 | 逐项核查与实跑见下 |

### 非阻塞观察（NOTE）

| 级别 | 位置 | 事实 |
| --- | --- | --- |
| NOTE 1（已解决） | `VERIFICATION.md:2063`、`rust/README.md:1505` | 已按本 NOTE 修正，与实际一致：两处现均为「新增 22 条 `accounts:` 断言，另改写 2 条旧断言（卡片标题提示、`contextmenu opens edit form`）」，并明确「断言名集合 +24 / −2、净 +22」（README：`22 new … two earlier ones rewritten, 24 added names / 2 removed, net +22`）。复核：旧 183 → 新 205，`ok("…")` 名集合新增 24 个（含 2 条改写，真正新增 22）、移除 2 个旧名，净 +22；`VERIFICATION.md` 2117 行全 CRLF（bareLF=0）、`rust/README.md` 1689 行全 CRLF（bareLF=0）、`git diff --check` 无输出（exit 0）。 |
| NOTE 2 | `rust/apps/desktop/src/main.rs:453-457`、`electron/viewManager.ts:2058-2072`、`VERIFICATION.md:2054-2058`、`:2079` | 清缓存语义与 Electron 不完全同构：Electron `clearAccountSession` 是 `session.clearStorageData()+clearCache()` 原地清、`authExpired=false`、把当前活跃 tab 重新 `loadURL(account.url)`、不关窗/不休眠/不改 active；Rust `clear_account_data` 关窗 + 写 `hibernated` + 若 active 则清 `active_account_id` 并落盘 + 删整个 `accounts/<id>` profile 目录。正文/README 如实描述了 Rust 行为、confirm 文案也告知会关窗并需重登，但缺口列表只提了 confirm 按钮文案未复刻，未显式写出与 Electron 的上述差异（`main.rs:453` 注释「mirrors Electron `clearAccountSession`」略宽）。Tauri 删 profile 必须先关窗，属合理实现取舍。 |
| NOTE 3 | `rust/apps/desktop/ui/app.js:204-267`、`electron/menu.ts:45-170` | 搬入的五项在 Electron 模板中的相对位置是「刷新页面 … 编辑账号设置 / 复制备注 … 清除此账号登录缓存 / 删除账号」；Rust 为「刷新当前账号 / 复制备注 / 分隔 / 编辑账号设置… / 分隔 / 清除… / 删除…」，复制备注与编辑顺序对调且分隔位置不同；另 `copyAccountNote` 复制的是 `acc.note.trim()` 后的文本、纯空白备注禁用，Electron 复制原值并用 `Boolean(account.note)` 判启用。功能等价，无用户可见风险。 |
| NOTE 4 | `rust/scripts/ui_smoke.mjs:366-370` vs `rust/apps/desktop/src/main.rs:439-445` | 假后端 `reload_account` 在 `db.hibernated.includes(a.id)` 时抛错，真命令只按 `get_webview_window(account_label(&id))` 是否存在判断（不读 `hibernated`）；因 UI 对休眠号禁用该项，smoke 不会触发差异。假 `clear_account_data` 固定返回 `activeAccountId: null` 且不记录/清理 active，断言只看 `hibernated` 与卡片 `.hibernated`，未覆盖「清非活跃号时 active 不变」这条真后端分支。 |
| NOTE 5 | `rust/apps/desktop/src/main.rs:458-529` | `clear_account_data` 用两次独立加锁（先校验存在、关窗后再改状态），两锁之间若并发 `delete_account` 同 id，可能给已删除账号写 `hibernated` 并尝试删目录；另 `remove_dir_all` 20×100ms 失败时状态已保存且已 `emit_snapshot`，函数仍返回 Err（文档缺口已写明「账号已记休眠，需手动清理 / 重试」）。均属低概率边界，不阻塞。 |
| NOTE 6 | `dist/MuseDesk/README.txt:5`、`rust/apps/desktop/src/main.rs:660-668`、`rust/crates/musedesk-runtime/src/view_spec.rs:21-22` | 产物 README 写「WebView2 隔离目录在 `%LOCALAPPDATA%\com.musedesk.rust\accounts\<id>\`」，实际 `app.path().app_data_dir()` 为 Roaming，真机 `C:\Users\sfkj\AppData\Roaming\com.musedesk.rust\accounts\{acct-1a28888b5ad-0,acct-1a28888b60a-1}` 下各有 `EBWebView`，`%LOCALAPPDATA%\com.musedesk.rust` 只有主窗 `EBWebView`（`VERIFICATION.md:945` 亦记 `%APPDATA%\com.musedesk.rust\accounts` 为普通 Roaming 目录）。该行非本轮新增（本轮只加右键菜单说明），但随 1080 B 新版 README 重新打包。 |

### 核查事实（逐项）

- **smoke（通过）**：仓库根实跑 `node rust/scripts/ui_smoke.mjs` → **`205 passed, 0 failed, 205 total`**（exit 0），覆盖新菜单 5 项顺序、2 分隔、空备注复制禁用、有备注复制写剪贴板（stub 读回 `主号`）、刷新调 `reload_account {id}` 后关菜单、休眠号刷新禁用、清缓存取消不调用 / 确认调 `clear_account_data` 后卡片 `.hibernated`、指针越界夹回视口、mousedown 外部 / Escape 关菜单、删除项 `.danger` 且 `delete_account` 后卡片移除。`ok("…")` 名集逐条比对：旧 183 unique / 新 205 unique，新增 24 条（均 `accounts:`）、移除 2 条旧名，净 +22；计数措辞见 NOTE 1。假后端命令确实进入 `window.__calls` 且断言按调用次数 + `args.id` 判定，非空转（4 组对照逐条印证）。
- **对照实验（通过，临时副本重跑，未动仓库）**：把 `scripts/ui_smoke.mjs` 与 `apps/desktop/ui/{app.js,style.css,index.html}` 复制到系统 `%TEMP%` 临时目录（副本 `app.js` sha256 前缀 `60919d7a692c`、57990 B），按 `p833_cf.py` 同样替换逐组跑 `node`：baseline 205/0；CF-A 去除 `await invoke("reload_account", …)` → **204 passed, 1 failed**，红 `accounts: menu reload invokes reload_account for that account`；CF-B 去除 `copyAccountNote` 判定 → **204 / 1**，红 `accounts: copy note writes the account note to the clipboard`；CF-C 去除 `state = await invoke("clear_account_data", …)` → **202 / 3**，红 `accounts: confirming clear cache invokes clear_account_data for that account`、`accounts: cleared account re-renders as hibernated`、`accounts: reload disabled for a hibernated account`；CF-D 去掉 `window.confirm(…)` 守卫 → **203 / 2**，红 `accounts: cancelling the clear-cache confirm invokes nothing`、`accounts: confirming clear cache invokes clear_account_data for that account`。红名与数量与 `VERIFICATION.md:2074-2079`、`rust/README.md:1507-1508` 逐条一致。仓库 `app.js` sha256 仍为 `60919d7a692c329ed8985ec402329536d5b5714dd56337e4e5b876a41f9bb2a3`（57990 B），与 `verify-shell/app.js.p833.cf.bak` 字节一致；临时目录已删。
- **构建日志与产物（通过）**：`verify-shell/p833_build.log` 8 行纯 LF，首行 `09:31:46`、末行 `09:33:53`、`Finished release profile [optimized] target(s) in 2m 07s`、`exit=0`；`rust/target/release/musedesk-desktop.exe` 7,955,968 B mtime `2026-12-20 09:33:51` sha256 `f6a090001d98bf578d85775a93ebe8ac165aeefe8877fa38818bd5982fd23f39`；`dist/MuseDesk/MuseDesk.exe` 7,955,968 B mtime `2026-12-20 09:34:42` **sha256 相同**；源码 mtime 均早于编译产物（main.rs 09:29:01 / style.css 09:29:06 / index.html 09:26:09 / ui_smoke 09:29:54；app.js 工作区 mtime 09:38:23 来自对照恢复但内容哈希与备份同）。
- **dist README / zip（通过）**：`dist/MuseDesk/README.txt` 1,080 B、UTF-8 BOM（`EF BB BF`）、13 行、`CRLF=13 / bareLF=0`，内容含右键菜单五项与点 ⚙ 说明；`dist/MuseDesk-0.1.0-win-x64.zip` 2,513,856 B，条目 `MuseDesk/MuseDesk.exe` 7,955,968 B（sha256 前缀 `f6a090001d98bf57`，与 dist exe 同）、`MuseDesk/README.txt` 1,080 B（sha256 前缀 `e6ed64e95f6b234f`，与 dist README 同）。README 路径行问题见 NOTE 6。
- **真壳留档（通过）**：`verify-shell/p833_real.out` 10 行纯 LF，逐行与 `VERIFICATION.md:2064-2069`、`rust/README.md:1509-1518` 一致：baseline `{n:2,active:"acct-1a28888b5ad-0",names:["muse-A","muse-B"],hibernated:[]}`；create `acct-1a291186a24-1 / n:3 / dirBeforeWake:false`；wake `hits:1, dirExists:true`；menu-open 五项数组、`seps:2`、`pointer:[36,258]`、`left/top` 36/258px、`inViewport:true`、`copyDisabled:false`、`reloadDisabled:false`、`secure:true`、`clipApi:true`；reload `hits 1→2`、`menuHidden:true`、`alerts:[]`；copy-note `clipboard:"P833备注测试"`、`matches:true`；clear-cache `dirBeforeClear:true, dirGone:true, dirWaitMs:467, clearedState:true`、confirm 文案含账号名与「重新登录」、`cardHibernated:true`；dismiss `reloadDisabled:true, closedByEsc:true, closedByOutside:true`；delete `n:2`、active null、hibernated []、confirm 文案；cleanup `accountsJsonSameAsBackup:true`、`backupActive:"acct-1a28888b5ad-0"`、`dirs:["acct-1a28888b5ad-0","acct-1a28888b60a-1"]`、`dirsMatchBackup:true`。`verify-shell/run_p833.mjs` 13,319 B 存在，CDP/PID 与 `builds.log` 末行 build 35 一致。
- **真机数据与进程（通过）**：`C:\Users\sfkj\AppData\Roaming\com.musedesk.rust\accounts.json` 863 B sha256 `ffc1f1f1f641c2ae233deeb427b9e919ee7dac1a4c6f65ffebc9a78a707496e6`，与 `p833_accounts.backup.json`、`p832_accounts.backup.json`、`p832c_accounts.before-p833.json` 三份均**字节相同**（JSON 相同）；2 个真号 `muse-A` / `muse-B`，`settings.activeAccountId = "acct-1a28888b5ad-0"`，文件无 `hibernated` 字段；`accounts/` 仅 `acct-1a28888b5ad-0`、`acct-1a28888b60a-1` 两目录（内各 `EBWebView`）；`tasklist //FI "IMAGENAME eq MuseDesk.exe"` →「没有运行的任务匹配指定标准」。
- **截图（通过）**：查看 `verify-shell/shots-release/08-account-menu.png`：菜单浮在 `P833-菜单号` 卡片上，五项 `刷新当前账号 / 复制备注 / 编辑账号设置… / 清除此账号登录缓存… / 删除账号…`、两条分隔、`删除账号…` 红色，页脚「活跃上限 3 · 已休眠 0 / 3」，与文档描述一致。
- **行尾与工作区（通过）**：`VERIFICATION.md` 2117 行全 CRLF（`CRLF=2117, bareLF=0`）、`rust/README.md` 1689 行全 CRLF、`rust/scripts/ui_smoke.mjs` 1137 行全 CRLF、`rust/apps/desktop/src/main.rs` 737 行全 CRLF；`REVIEW.md`（追加前 2947 行）、`rust/apps/desktop/ui/{app.js(1808),style.css(1443),index.html(236)}` 全 LF（`bareCR=0`）；`git diff --check` 无输出 exit 0；`git status --porcelain` 仅原 7 个 M 文件 + 本 `REVIEW.md`，无未跟踪新文件，未 commit/push。
- **代码逻辑（通过）**：`main.rs:439-445` `reload_account` 先锁内校验 id 存在 → 释放锁 → `get_webview_window(account_label(&id))` 无窗 `Err("account window is not open: {id}")` → `win.eval("window.location.reload()")` 映射错误；`:458-529` `clear_account_data` 校验 → 有窗 `win.close()` 失败即 `Err`（尚未改状态）→ 锁内 `hibernated.insert` + active 仅等于该 id 时清空 + `store.save` + `snapshot_of` + 取 `account_data_dir(&state.app_data_dir,&id)` → 锁外 `emit_snapshot` → `remove_dir_all` 20 次、`NotFound` 视为成功、失败间隔 100ms `tokio::time::sleep`（`tokio` features `["sync","time"]`，`Duration` 已导入）→ 最后失败 `Err("clear account data: {e}")`；两命令已注册 `:702-703`。`app.js:164-295` 菜单：`closeAccountMenu` 先隐藏清内容再调用并置空 `ctxMenuDismiss` 移除 4 个监听；`openAccountMenu` 开头先关旧菜单、按需建 5 个 `role=menuitem` 按钮（禁用项 `disabled`+`.disabled`）、先置于 (0,0) 量 `getBoundingClientRect` 后夹回视口、注册 `document` 捕获 `mousedown`（菜单外）/`keydown Escape` 与 `window` 捕获 `scroll`/`blur`，关闭时全部按同参数 `removeEventListener`，无泄漏；点击任意项先 `closeAccountMenu()` 再 `try/await run() catch console.error+alert`；`render():297` 开头 `closeAccountMenu()` 对重渲染安全；`li.title:311` 与 `contextmenu:379` 改接菜单；`copyAccountNote:178-202` clipboard 失败回退 textarea+`execCommand("copy")`；`deleteAccountFlow:279` 与卡片 ✕ 共用（confirm 文案沿用，`render()+renderBots()`）；`clearAccountDataFlow:286` confirm 文案与真壳回显一致后 `clear_account_data` + `render()`。`style.css:1384-1443` 全部变量（`--hairline/--page/--ink/--accent-soft/--accent/--flag/--tertiary`）在 `:1-12` 有定义，z-index 1000 高于既有 4/5，无同名类冲突；`index.html:232` 结构正确。
- **原仓库对齐与未搬项（通过，差异见 NOTE 2/3）**：对照 `electron/menu.ts:35-185` 模板：刷新页面对应 `刷新当前账号`（Rust 休眠号禁用且无 ignoreCache，Electron 无窗会先唤醒、另有强制刷新项——文档缺口已披露）；编辑账号设置对应 `编辑账号设置…`；复制备注对应 `复制备注`；清缓存对应 `清除此账号登录缓存…`（差异见 NOTE 2，confirm 按钮文案未复刻已披露）；删除账号对应 `删除账号…`（Rust confirm 文案「不会删除其本地数据目录」沿用旧 pass，Electron 弹窗另述关闭 active tabs——既有行为）。未搬项：在右侧分屏打开 / 关闭右侧分屏、独立窗口（副屏）、接力、新建子标签页、强制刷新、静音 / 置顶开关、额度冷却倒计时、唤醒 / 休眠、同步形象与名称、开发者工具，`VERIFICATION.md:2072` 与 `rust/README.md:1520-1527` 逐项列出，与 `electron/menu.ts` 未搬部分一致（`Sidebar.tsx:280-288` 右键入口已改为菜单，与 Electron `Sidebar.tsx:280-288` 行为一致）。

### 必须修改项（若有）

无（结论 PASS WITH NOTES）。

### 结论

**PASS WITH NOTES**（高 0 / 中 0 / 低 0；NOTE 6）。Rust 命令、前端菜单生命周期、样式、smoke 断言与对照、构建/打包产物、真壳 10 段留档、截图与真机数据全部实测对上，未发现功能性缺陷或必须修改的文档不实；6 条 NOTE 分别为断言计数口径（已按审查修正闭合，实际 +24/−2、净 +22 正确）、清缓存与 Electron 原地清空的语义差异未在缺口显式对比、菜单顺序/复制备注 trim 小差异、冒烟假后端与真后端在休眠/active 上略简化、`clear_account_data` 两锁竞态与删目录失败后的已提交状态、以及 dist README 既有 `%LOCALAPPDATA%` 路径误写。

## rev51：P8.34 右键菜单开关项（独立审查）

### 独立审议（P8.34 全轮）

- 初审结论：**FAIL**（高 0 / 中 1 / 低 2；NOTE 5）——`app.js` 三项开关逻辑与 Electron 标签、17 条新断言、4 组对照、222 smoke、runtime 全套、构建/打包产物与哈希、真机状态和真壳未验证披露全部实测对上；扣分只在文档/留档中对实际不符的三处表述（引用不存在的 `p834_accounts.backup.json` 并声称字节相同、断言新增计数 18 vs 实际 17、`p834_build.log`「首行 Compiling」），均为文档修正，无需改代码或重编。
- 复检（主代理就地改文档后）：三条必须修改项均已修毕、`app.js`/`ui_smoke.mjs` 字节未动（`10c740928593…` / 58,757 B；`git diff --stat` 仍只 `REVIEW.md`/`VERIFICATION.md`/`rust/README.md`/`app.js`/`ui_smoke.mjs` 五个文件）、`VERIFICATION.md` 2147 行全 CRLF / `rust/README.md` 1713 行全 CRLF / `ui_smoke.mjs` 1206 行全 CRLF / `app.js` 1830 行纯 LF（`git ls-files --eol`：VERIFICATION、README、ui_smoke `w/crlf`，app.js `w/lf`）；但修订时顺带改写的开关位置措辞新引入一处与 `electron/menu.ts` 不符（Electron 只有休眠/唤醒在额度冷却之后，静音/置顶在其之前），残留低 1，复检结论 **FAIL**（高 0 / 中 0 / 低 1；NOTE 5），详下。
- 复检 2（主代理改开关顺序表述后）：`VERIFICATION.md:2101` 现为「菜单顺序：Rust 为 刷新当前账号 → 静音 → 置顶 → 休眠 → 复制备注 → …；Electron（`electron/menu.ts:75-133`）为 刷新页面 → 强制刷新 → 静音 → 置顶 → 额度冷却 submenu → 休眠 / 唤醒 → … → 复制备注，即静音 / 置顶在额度冷却**之前**、仅休眠 / 唤醒在其之后，Rust 因缺强制刷新 / 额度冷却两项而把三项连排在刷新之后」；`rust/README.md:1542-1545` 现为「the three toggles sit between reload and copy-note (reload → mute → pin → sleep), whereas Electron's order is reload → force reload → mute → pin → cooldown submenu → sleep, i.e. only sleep comes after the cooldown」——两者与 `electron/menu.ts:75-133` 实测一致（刷新页面 75 / 强制刷新 79 / 静音 83 / 置顶 89 / 额度冷却 95-115 / 休眠·唤醒 122）；`VERIFICATION.md:2147` 缺口 bullet「「休眠释放内存 / 唤醒账号」放在「刷新当前账号」之后（Electron 在额度冷却 submenu 之后）」与之不矛盾（Electron 休眠确在冷却之后、Rust 休眠确在刷新之后，只是未写中间隔着静音 / 置顶，措辞略粗但非不实）。**但** `verify-shell/p834_docs.py` 只同步了 README 段（:77-78），其 `section` 里对应 `VERIFICATION.md:2101` 的未搬 bullet（:31）仍保留旧错句「三项开关位置在「刷新当前账号」之后、「复制备注」之前，Electron 的这三项在额度冷却 submenu 之后（Rust 壳尚无强制刷新 / 额度冷却项）」——重跑生成器会把错句写回，故第 4 条文档部分已修毕、生成器同步未落实，改列第 5 条（低 1）。`VERIFICATION.md` 2147 行全 CRLF、`rust/README.md` 1714 行全 CRLF、`ui_smoke.mjs` 1206 行全 CRLF、`app.js` 1830 行纯 LF；`git diff --stat` 仍只 5 个文件（`REVIEW.md` / `VERIFICATION.md` / `rust/README.md` / `app.js` / `ui_smoke.mjs`）；`app.js` sha256 `10c7409285932c84384fd4b9b42731ddbb40be94757d55ca76e7d6558b31e3a3`（58,757 B）、`ui_smoke.mjs` sha256 `0ee5333c4280aa2a1d19ae6ea30ee143e4b1ea025554cc2241c9c23c44f7bbe7` 均未变。
- 复检 3（主代理同步 `p834_docs.py` 后，只读确认）：`verify-shell/p834_docs.py:31` 的未搬 bullet 现为「……；菜单顺序：Rust 为 刷新当前账号 → 静音 → 置顶 → 休眠 → 复制备注 → …；Electron（`electron/menu.ts:75-133`）为 刷新页面 → 强制刷新 → 静音 → 置顶 → 额度冷却 submenu → 休眠 / 唤醒 → … → 复制备注，即静音 / 置顶在额度冷却**之前**、仅休眠 / 唤醒在其之后，Rust 因缺强制刷新 / 额度冷却两项而把三项连排在刷新之后。」——与 `VERIFICATION.md:2101` 从「菜单顺序」起逐字一致；全文已无旧句「三项开关位置在」「Electron 的这三项在额度冷却 submenu 之后」及 README 旧句「whereas Electron puts them after the cooldown submenu」（`in` 检查均 False），README 段 `:77-78` 仍为新句；脚本未重跑，仓库内 `VERIFICATION.md`（2147 行 CRLF）/ `rust/README.md`（1714 行 CRLF）未变。
- 审查范围：`git diff`（工作区 4 个 M 文件 `+151 −8`：`VERIFICATION.md`、`rust/README.md`、`rust/apps/desktop/ui/app.js`、`rust/scripts/ui_smoke.mjs`；`rust/apps/desktop/src/main.rs` / `ui/style.css` / `ui/index.html` 无 diff）；原仓库 `electron/menu.ts:39-185`；仓外 `verify-shell/{p834_smoke.out,p834_cf.out,p834_cf.py,p834_build.log,p834_build.log.tmp,run_p834.mjs,p834_screen.mjs,app.js.p834.cf.bak,builds.log,p833_accounts.backup.json,p832_accounts.backup.json,p832c_accounts.before-p833.json}`、`dist/MuseDesk/{MuseDesk.exe,README.txt}`、`dist/MuseDesk-0.1.0-win-x64.zip`、`rust/target/release/musedesk-desktop.exe`、`%APPDATA%/com.musedesk.rust/{accounts.json,accounts/}`、`%LOCALAPPDATA%/com.musedesk.rust/EBWebView/`、`rust/target/debug/musedesk-desktop.exe`。只读仓库；四组对照在系统临时目录副本（`scripts/ui_smoke.mjs` + `apps/desktop/ui/*`）上重做并已放开，未改仓库 `app.js`；唯一写入为本 `REVIEW.md`（第 2 行插入 `<!-- rev: p8.34-menu-toggles -->` + 末尾追加本节，纯 LF）。

### 发现表

| 严重度 | 位置 | 事实 | 依据 |
| --- | --- | --- | --- |
| 中 | `VERIFICATION.md:2100`、`verify-shell/builds.log:16` | 两处写「`accounts.json` 与 `verify-shell/p834_accounts.backup.json` 字节相同」，但 `verify-shell/` 下**没有** `p834_accounts.backup.json`（`run_p834.mjs` 顶层 `const cdp = await connect(port)` 在 `copyFileSync(accountsJson, backupFile)` 之前就抛错，备份从未生成），该比对不可能发生。实际 `accounts.json`（863 B，mtime 12-20 09:37，自 p833 未动）与 `p833_accounts.backup.json`（以及 `p832_accounts.backup.json`、`p832c_accounts.before-p833.json`）字节相同 | `ls verify-shell | grep p834` 无该文件；`cmp` 对三份既有备份全 SAME |
| 低 | `VERIFICATION.md:2094`、`rust/README.md:1531-1532` | 「新增 18 条 `accounts:` 断言」/「18 new `accounts:` assertions」与实际差 1：`git diff` 19 行 `ok("` 增、2 行删（其中 1 行同名只改期望 5/2→8/3、1 行 `five`→`eight` 改名），真正新增 **17** 条断言；断言名集合 +18 / −1，`ok("` 调用点 202→219、passed 205→222 均净 +17。「新增 18 条 + 改名/改期望值 2 条」把改名那条算了两次，与同一句「净 +17」自相矛盾 | diff 逐行计数 + 断言名集合差 |
| 低 | `VERIFICATION.md:2098` | 「`verify-shell/p834_build.log` 首行 `Compiling musedesk-desktop`」不实：实际 7 行，第 1–3 行是 cargo `config.toml` 弃用 warning，`Compiling musedesk-desktop` 在第 4 行，`Finished ... in 3m 31s` 第 5 行、`exit=0` 第 6 行、`10:15:20` 第 7 行 | `nl -ba verify-shell/p834_build.log` |

### 非阻塞观察（NOTE）

| 级别 | 位置 | 事实 |
| --- | --- | --- |
| NOTE 1 | `rust/README.md:1541` vs `VERIFICATION.md:2147` | 同一事实两处写法不同：README 写 WebView2 `ICoreWebView2::IsMuted`，VERIFICATION 缺口 bullet 写 `ICoreWebView2::put_IsMuted`；WebView2 接口是 `put_IsMuted` / `get_IsMuted`（无裸 `IsMuted` 方法），README 命名不准确，建议统一成 `put_IsMuted`。 |
| NOTE 2 | `VERIFICATION.md:2147`、`rust/README.md:1547-1548`、`electron/menu.ts:78-137`、`app.js:234-258` | 「休眠释放内存 / 唤醒账号」实际排在 刷新 → 静音 → 置顶 → 休眠 的最后，不是「紧跟刷新区 / 刷新当前账号之后」；三开关相对顺序（静音→置顶→休眠）与 Electron 一致，真正差异只是 Electron 中间还夹着「强制刷新（忽略缓存）」「额度冷却倒计时」子菜单（均未搬）。建议措辞改为「在置顶项之后（Electron 的额度冷却子菜单之后）」。 |
| NOTE 3 | `rust/scripts/ui_smoke.mjs:328-378` | 假后端仍简化：`activate_account` 不模拟 `max_active_accounts` 淘汰受害者，`create_account` / `reorder_accounts` / `delete_account` / `clear_account_data` 仍返回常量 `activeAccountId: null`；本轮 17 条新断言不依赖这些路径，暂不影响，后续扩断言需注意。另 mute / pin 两项只断言状态与标签，未断言点击后 `menuEl` 隐藏（只有 sleep 断言 `menuEl.classList.contains("hidden")`），因重开菜单会先 `closeAccountMenu()` 掩盖；关闭机制本身已由既有「menu closes after reload」覆盖，非阻塞。 |
| NOTE 4 | `dist/MuseDesk/README.txt:5` | 仍写「WebView2 隔离目录在 `%LOCALAPPDATA%\com.musedesk.rust\accounts\<id>\`」，实际在 Roaming `%APPDATA%\com.musedesk.rust\accounts\<id>\`（`app_data_dir()`）；rev50 NOTE 6 已提，本轮刷新 1200 B 仍保留并随 2,513,971 B zip 重打包。 |
| NOTE 5 | `verify-shell/run_p834.mjs:16-24,198-213,225-230` | 可选脚本审读：① `const cdp = await connect(port)` 在 `try/finally` 之前，连接失败时不落任何输出文件（文档已披露）；② 步骤 6/7 依赖 `menuAfterWake` eval 留下的打开菜单直接点 `sleep`，若中间插入任何会 `render()` 的 `waitFor` 就会 `closeAccountMenu()` 使点击落空（可行但脆）；③ `srv.close()` 未 await；④ cleanup 用 `JSON.stringify` 比键序（与 p833 同款）。补跑前建议把 `connect` 包进 try 并在失败时也写 `p834_real.out`。 |

### 核查事实（逐项）

- **工作区与范围（通过）**：`git status --short` 仅 4 个 M 文件（`VERIFICATION.md` / `rust/README.md` / `rust/apps/desktop/ui/app.js` / `rust/scripts/ui_smoke.mjs`）；`git diff --stat` `4 files changed, 151 insertions(+), 8 deletions(-)`；`main.rs`、`style.css`、`index.html` 无 diff；`git diff --check` 无输出 exit 0；改动内容与 VERIFICATION 描述逐条一致。
- **smoke（通过）**：仓库根实跑 `node rust/scripts/ui_smoke.mjs` → **`222 passed, 0 failed, 222 total`**（exit 0）；`verify-shell/p834_smoke.out` 共 224 行，222 行 `PASS`、0 行 `FAIL`、末行同值。17 条新断言逐条核对：全部有真实状态或调用参数检查（精确 patch JSON `{"muted":false}` / `{"muted":true}` / `{"pinned":false}` / `{"pinned":true}` + `args.id` + 调用计数 + 徽标文本 / `.pinned` / `.hibernated` 类 + 标签翻转 + `reload.disabled` + `menuEl.hidden`），无恒真 / 空断言；前置状态 acc-1 确为 muted + pinned + live（前序步骤 `ui_smoke.mjs:865-885` 所设）。
- **对照实验（通过，独立重做）**：系统临时目录副本（`app.js` sha256 前缀 `10c740928593`、58757 B）按 `p834_cf.py` 同款改法逐组跑：CF-A `215 passed, 7 failed`（7 条红名与 `p834_cf.out` 完全一致）、CF-B `221 / 1`（`accounts: menu mute label reflects the muted account`）、CF-C `219 / 3`（`menu wake invokes activate_account for that account` / `woken card is no longer hibernated` / `woken account menu returns to 休眠释放内存`）、CF-D `221 / 1`（`hibernated account menu offers 唤醒账号`）；恢复后哈希相同。仓库 `app.js` sha256 `10c7409285932c84384fd4b9b42731ddbb40be94757d55ca76e7d6558b31e3a3`、58757 B，与 `verify-shell/app.js.p834.cf.bak` `cmp` 相同。
- **代码逻辑（通过）**：`app.js:230-233` `toggleFlag` 只调 `update_account {id, patch}` 后 `render()`；`:241-248` `acc.muted ? "取消静音" : "静音此账号"` / `acc.pinned ? "取消防休眠置顶" : "置顶防休眠"`，patch 分别为 `{muted:!acc.muted}`、`{pinned:!acc.pinned}`（只含单个键）；`:249-257` `isHibernated(acc.id) ? activate_account : hibernate_account`（方向正确）；`:258` 补第 3 条 `ctx-sep` → 8 项 3 分隔；点击仍走 `addItem`（`:216-226`）先 `closeAccountMenu()` 再 `try { await run() } catch { console.error; alert }`；`render()`（`:319-320`）开头 `closeAccountMenu()`，无监听器泄漏。标签与 `electron/menu.ts:82-137` 逐字一致（`取消静音` / `静音此账号`、`取消防休眠置顶` / `置顶防休眠`、`唤醒账号` / `休眠释放内存`）。真实 Rust 后端 `main.rs:203-268` `update_account` 对只含 muted / pinned 的 patch `spec_restart=false` 不关窗并 `emit_snapshot`；`activate_account:313-380`、`hibernate_account:383-402` 语义与调用方向匹配，均返回 `StateSnapshot` 可直接赋给 `state`。
- **构建与产物（通过，除必要修改 3 的行号表述）**：`p834_build.log` 7 行（3 行 warning + 第 4 行 `Compiling musedesk-desktop`、第 5 行 `Finished ... 3m 31s`、第 6 行 `exit=0`、第 7 行 `10:15:20`）；`rust/target/release/musedesk-desktop.exe` 7,956,480 B、mtime 10:15:17、sha256 `34c136f2d81db527cecac143a4c6b1d008c08f4df689c53ce1b3f122a84af5fa`；`dist/MuseDesk/MuseDesk.exe` 7,956,480 B、mtime 10:15:36、sha256 相同；`dist/MuseDesk/README.txt` 1200 B、BOM `EF BB BF`、14 行全 CRLF（`CRLF=14, LF=14, 无裸 LF`），正文已含 8 项右键菜单与三开关两态；`dist/MuseDesk-0.1.0-win-x64.zip` 2,513,971 B，条目 `MuseDesk/MuseDesk.exe` 7,956,480 B（sha `34c136f2d81db527`）、`MuseDesk/README.txt` 1200 B（sha `7203ad1ea6ee6264`）均与 dist 一致；`builds.log` 末行 build 36 含 10:11:46 → 10:15:20 / 3m31s / 7,956,480 B / 1200 B 14 行 / zip 2,513,971 B / 真壳未验证说明。
- **Rust 单测回归（通过）**：实跑 `cargo test --offline -p musedesk-runtime --config 'source.tuna.registry="sparse+https://mirrors.tuna.tsinghua.edu.cn/crates.io-index/"'` exit 0 → 1 / 23 / 13 / 4 / 26 / 13 / 13 passed（+ doc 0），与 `VERIFICATION.md:2096` 逐项一致。
- **披露诚实与真机状态（部分通过，见必须修改 1）**：`VERIFICATION.md:2100`、`rust/README.md:1535-1541`、`builds.log:16` 三处均明确写「真壳验收未执行 / NOT executed / 真壳未验证」并给出原因（会话 1 自 10:05:01 断开、WebView2 不起 renderer、CDP 仅空白 `page` target、旧 12-19 debug exe 同样、`tscon` 错误 5）及「无 `p834_real.out`、无 09 截图、`run_p834.mjs` 未跑通、脚本自身未验证」——无把未跑写成通过；实测 `verify-shell/` 确无 `p834_real.out` 与 `p834_accounts.backup.json`，`shots-release/` 无 `09*`，`p834_screen.mjs` 存在；`tasklist` 现无 `MuseDesk.exe`；`%APPDATA%/com.musedesk.rust/accounts/` 仅 `acct-1a28888b5ad-0`、`acct-1a28888b60a-1` 两目录；`%LOCALAPPDATA%/com.musedesk.rust/EBWebView/DevToolsActivePort` 不存在；`rust/target/debug/musedesk-desktop.exe` 存在（12-19 19:47，15,263,744 B）。实际 `accounts.json` 863 B、mtime 09:37，与 `p833_accounts.backup.json` 字节相同（佐证本轮确未动真机数据）；**但被引用的 `p834_accounts.backup.json` 不存在**。
- **未搬项披露（通过）**：README 与 VERIFICATION 缺口 bullet 一致列出 分屏 / 独立窗口 / 接力 / 新子标签 / 强制刷新（忽略缓存）/ 额度冷却倒计时 / 同步形象与名称 / 开发者工具，与 P8.33 段（`VERIFICATION.md:2146`）剩余项一致（静音、置顶、休眠·唤醒已从清单移出）；新增披露「静音未接 WebView2 真实音频静音（Tauri `WebviewWindow` 无 `setAudioMuted`，Tauri 2 `with_webview` + `PlatformWebview::controller()` 取 `ICoreWebView2::put_IsMuted`）」与代码事实相符（`app.js` 只写 `muted` + 徽标，`main.rs` 无 WebView2 静音调用；README 命名见 NOTE 1）。
- **行尾与工作区（通过）**：`VERIFICATION.md` 2147 行全 CRLF（`CRLF=2147, LF=2147`）、`rust/README.md` 1711 行全 CRLF、`rust/scripts/ui_smoke.mjs` 1206 行全 CRLF、`rust/apps/desktop/ui/app.js` 1830 行纯 LF（`CR=0`）；`REVIEW.md` 追加前 2993 行纯 LF（`CRLF=0, CR=0`），追加后复核仍纯 LF。未 commit/push，无未跟踪文件。

### 必须修改项（若有）

1. （中）更正不存在的证据引用 —— **已修毕（复检通过）**：`VERIFICATION.md:2100` 现为「`accounts.json`（863 B）与 `verify-shell/p833_accounts.backup.json`（及 p832 备份）字节相同（`run_p834.mjs` 顶层 `connect()` 在建备份前就抛错，`p834_accounts.backup.json` 未生成）」；`verify-shell/builds.log` 末行（build 36）现为「accounts.json 与 p833_accounts.backup.json 字节相同（p834_accounts.backup.json 未生成）」；`p834_docs.py` 源文案同步。与实测一致（`cmp` 对 p833/p832 三份备份全 SAME，`verify-shell` 确无 `p834_accounts.backup.json`）。
2. （低）断言计数更正 —— **已修毕（复检通过）**：`VERIFICATION.md:2094` 现为「新增 17 条 `accounts:` 断言、另改名 1 条（`menu lists the five ported items in order` → `…eight…`）与改期望值 1 条（`contextmenu opens the account menu` 5/2 → 8/3）……（`ok("…")` 源码调用点 202 → 219（19 加 / 2 删，净 +17）；断言名集合 +18 / −1）」；`rust/README.md:1531-1533` 现为「17 new `accounts:` assertions plus one renamed and one expectation widened (19 added / 2 changed, net +17)」。与实测计数（19 行 `ok("` 增 / 2 行删、断言名集合 +18 / −1、passed 205→222）一致。
3. （低）编译日志首行表述 —— **已修毕（复检通过）**：`VERIFICATION.md:2098` 现为「`verify-shell/p834_build.log` 共 7 行：前 3 行 cargo config 弃用 warning、第 4 行 `Compiling musedesk-desktop`、第 5 行 `Finished … 3m 31s`、第 6 行 `exit=0`」，与 `nl -ba` 实测一致（第 7 行 `10:15:20` 未列出，无妨）。
4. （低，修订中新引入）开关位置措辞把 Electron 侧写错 —— **文档部分已修毕（复检 2 通过），生成器未同步（转第 5 条）**：`VERIFICATION.md:2101` 现为「菜单顺序：Rust 为 刷新当前账号 → 静音 → 置顶 → 休眠 → 复制备注 → …；Electron（`electron/menu.ts:75-133`）为 刷新页面 → 强制刷新 → 静音 → 置顶 → 额度冷却 submenu → 休眠 / 唤醒 → … → 复制备注，即静音 / 置顶在额度冷却**之前**、仅休眠 / 唤醒在其之后，Rust 因缺强制刷新 / 额度冷却两项而把三项连排在刷新之后」；`rust/README.md:1542-1545` 现为「the three toggles sit between reload and copy-note (reload → mute → pin → sleep), whereas Electron's order is reload → force reload → mute → pin → cooldown submenu → sleep, i.e. only sleep comes after the cooldown」，与 `electron/menu.ts:75-133` 实测一致（刷新 75 / 强制刷新 79 / 静音 83 / 置顶 89 / 额度冷却 95-115 / 休眠·唤醒 122）；`VERIFICATION.md:2147` 缺口 bullet 原句「「休眠释放内存 / 唤醒账号」放在「刷新当前账号」之后（Electron 在额度冷却 submenu 之后）」与新句不矛盾（Electron 休眠确在冷却之后、Rust 休眠确在刷新之后，仅未写中间隔着静音 / 置顶），非阻塞。
5. （低，生成器未同步）`verify-shell/p834_docs.py:31` 的 `section` 未搬 bullet 曾保留旧错句「三项开关位置在「刷新当前账号」之后、「复制备注」之前，Electron 的这三项在额度冷却 submenu 之后（Rust 壳尚无强制刷新 / 额度冷却项）」（重跑会写回 `VERIFICATION.md:2101`）——**已修毕（复检 3 通过）**：:31 现为与 `VERIFICATION.md:2101` 同一整句「……；菜单顺序：Rust 为 刷新当前账号 → 静音 → 置顶 → 休眠 → 复制备注 → …；Electron（`electron/menu.ts:75-133`）为 刷新页面 → 强制刷新 → 静音 → 置顶 → 额度冷却 submenu → 休眠 / 唤醒 → … → 复制备注，即静音 / 置顶在额度冷却**之前**、仅休眠 / 唤醒在其之后，Rust 因缺强制刷新 / 额度冷却两项而把三项连排在刷新之后」，从「菜单顺序」起逐字一致；全文已无旧句（`三项开关位置在` / `Electron 的这三项在额度冷却 submenu 之后` / `whereas Electron puts them after the cooldown submenu` 检查均 False），README 段 :77-78 仍为新句。至此所有必须修改项闭合。

### 结论

**PASS WITH NOTES**（高 0 / 中 0 / 低 0；NOTE 5）——五条必须修改项全部闭合：p833 备份引用与 `p834_accounts.backup.json` 未生成说明、17 条新断言 + 改名 1 + 改期望值 1 的计数、7 行编译日志、`VERIFICATION.md:2101` 与 `rust/README.md:1542-1545` 的菜单顺序（静音 / 置顶在额度冷却**之前**、仅休眠 / 唤醒在其之后）均已按实测改对，`verify-shell/p834_docs.py:31` 生成器句子也已与 `VERIFICATION.md:2101` 逐字同步（旧错句不存在），`VERIFICATION.md:2147` 缺口 bullet 与之不矛盾；`VERIFICATION.md` 2147 行 / `rust/README.md` 1714 行全 CRLF，`app.js`（sha256 `10c740928593…`，58,757 B）与 `ui_smoke.mjs`（sha256 `0ee5333c4280…`）字节未动，`git diff --stat` 仍只 5 个文件。代码、smoke 222、4 组对照、runtime 回归、构建/打包产物、真壳未验证披露全部实测对上；NOTE 5 条保留为观察项（`put_IsMuted` 命名与开关位置措辞已随修订对齐，余为既有非阻塞观察）。


## rev52：P8.35 群聊节点 group_chat（独立审查）

### 独立审议（P8.35 全轮）

- 结论：**FAIL**（高 0 / 中 1 / 低 4；NOTE 7）——`group_chat` 的骨架扎实：29 条 runtime 测试 + 34 条 smoke 断言全部是真实状态/调用参数检查，独立复跑 `cargo test --offline -p musedesk-core -p musedesk-runtime` 得 `0 / 35 / 1 / 23 / 13 / 4 / 26 / 13 / 29 / 13 / 0 / 0`（与 `verify-shell/p835_test.out` 12 行 `test result` 逐项一致）、`node rust/scripts/ui_smoke.mjs` 得 `256 passed, 0 failed, 256 total`、`cargo check --offline -p musedesk-desktop` 无告警通过（本机 4m19s）、行号/行数/行尾/哈希/留档/生成器与文档全部实测对上，E5 对照在临时副本上重做为 `254 passed, 2 failed`（两条红名与声明逐字一致），E1–E4 按测试断言反推的红名集合也与声明逐条吻合。扣分点集中在 `round_sequence` 一个真实状态机缺陷（中 1）加四处低：决策 bot 的 dispatch 失败不计 `failed`（会被 `cacheable` 当干净结果缓存）、长上游 context 把群聊记录挤出 4000 字窗口、UI 标签「按勾选顺序发言」与实现不符、`transcript` 端口的文档描述与 `extract_port` 实际行为不符。
- 审查范围：`git diff`（9 个 M 文件 `+1282 −8`：`VERIFICATION.md` 47、`rust/README.md` 27、`app.js` 124、`index.html` 20、`catalog.rs` 14、`domain.rs` 9/1、`graph_flow.rs` 3/2、`executor.rs` 955/4、`ui_smoke.mjs` 83/1）+ 未跟踪 `rust/crates/musedesk-runtime/tests/p8_group_chat.rs`（1354 行）；`executor.rs:1317-1984`（`run_group_chat` / `group_turn` / `group_decide`）、`:2434-2706`（10 个 helper）、`:2350-2355`（`cacheable`）、`:155-161`（常量）；`musedesk-core/src/{domain.rs,catalog.rs,graph.rs,prompt.rs}`；`ui/{app.js,index.html}`；`ui_smoke.mjs:841-920`；仓外 `verify-shell/{p835_test.out,p835_smoke.out,p835_docs.py,executor.rs.p835.bak,app.js.p835.bak}`。只读仓库：未改任何源码/文档/测试，唯一写入为本 `REVIEW.md`（第 2 行插 `<!-- rev: p8.35-group-chat -->` + 末尾追加本节，纯 LF）；两组 app.js 对照在系统临时目录副本（`scripts/ui_smoke.mjs` + `apps/desktop/ui/{app.js,index.html,style.css}`）上跑，跑完已删。

### 发现表

| 严重度 | 位置 | 事实 | 依据 |
| --- | --- | --- | --- |
| 中 | `executor.rs:1491-1504` | `round_sequence` 的「reviewer 是成员」分支是 `for k in 0..=n { …; if id == rv { break; } }`：当 `reviewerBotId` 是 `botIds` 里**非末位**的成员时，环上排在其后的成员在**每一轮**都不发言（`reviewerBotId == botIds[0]` 时序列只有 `[rv]`，整场只有 reviewer 一人说话），不报错也无 warning；每轮起点固定 `member_ids[0]`（`:1525`），rework 后固定 `rework_from`（`:1654`，默认也是 `member_ids[0]`），后续轮次不会绕回来补上。29 条测试只覆盖「reviewer 是末位成员」（`:271`、`:392`、`:528`）与「reviewer 在成员之外」（`:615`），没有中间位用例 | 代码通读；`grep -n "reviewerBotId" p8_group_chat.rs` 的六处配置里 reviewer 不是末位成员就是不在 `botIds` 内 |
| 低 | `executor.rs:1982`（`.ok()?`）、`:1930` 注释、`:2350-2355` `cacheable` | 决策 bot 那一次 dispatch 失败被 `.ok()?` 吞成 `None`：`turns += 1` 与 `Fanout extra:1` 都记了，`failed_turns` 不记，`failed` 保持 0 → `cacheable` 返回 true，把「路由失败、退回轮转」的结果当干净结果缓存；且 auto 模式下 `turns != ok + failed`（`p8_group_chat.rs:795` 断言 turns=5，而 ok=3、failed=0） | 代码 + 测试 |
| 低 | `executor.rs:1569-1582`、`musedesk-core/src/prompt.rs:2,69` | context 是 `## 上游输入` 在前、`## 群聊记录` 在后拼成一整段交给 `assemble_prompt`，而 `assemble_prompt` 对每个 artifact 做 `truncate_chars(a.trim(), MAX_ARTIFACT_CHARS=4000)` **保头**截断；`tail_chars(…, 4000-240)` 只给标题留了 240 字余量，上游 `context` 一长（几千字）就把最新的群聊 turn 整段砍掉——正是注释里要保的东西 | 代码 |
| 低 | `index.html:202` vs `app.js:1053-1057` | 标签写「群聊成员（按勾选顺序发言）」，但 `syncGroupBots` 用 `document.querySelectorAll("#ins-group-bots input:checked")` 取的是**文档顺序**（= `wb.bots` 顺序），勾选先后不改变 `config.botIds` 顺序；`ui_smoke.mjs:898-901` 的断言也是文档顺序 `["bot-1","bot-2"]` | 代码 + smoke |
| 低 | `VERIFICATION.md:2116`、`VERIFICATION.md:2194` | 两处说 `transcript` 端口是「同内容 JSON：`verdict` / `rounds` / `reworks` / `turns` / 逐 turn entry」、「下游 Json 端口节点可读 `verdict` / `rounds` / `turns` / `transcript`」；实际 `extract_port(out, "transcript")` 只返回 `out["transcript"]`，即 **turn entry 数组**（`round`/`botId`/`name`/`role`/`kind`/`status`/`text`…），`verdict`/`rounds`/`reworks`/`turns` 只在 `runs.<id>.output` 顶层，端口上拿不到。29 条测试没有一条把 `transcript` 端口接出去验证 | `graph.rs:402-413` + `executor.rs:1881-1893` |

### 非阻塞观察（NOTE）

| 级别 | 位置 | 事实 |
| --- | --- | --- |
| NOTE 1 | `executor.rs:1631-1666` | reviewer 整轮失败（runner 报错 / 空回复，`entry.status = "failed"`、`text = ""`）走 `parse_verdict("") → "none"` 的 fails-open 分支：`verdict` 记 `"pass"` + warning，同时 `failed: 1`（因此不进缓存）。下游按 `verdict` 分流会把「审核根本没回」当通过，只能从 `failed` / `transcript[].status` 看出。`VERIFICATION.md:2194` 的「无行 / 未知词 fails open」勉强覆盖，建议下一轮区分 `verdict = "review_failed"`。 |
| NOTE 2 | `executor.rs:1802-1866` | auto 模式在 `pending.len() == 1`（只剩最后一位成员或只剩 reviewer）时仍花一次 dispatch 问决策 bot（候选只有一个 + 「全部」），其「无解」还会多记一条 warning：`p8_group_chat.rs:794-795` 的第二次 decider 调用正是这种（候选只有 写码），该测试断言的那条 warning 就是它产生的。改成 `pending.len() > 1` 才问可省一次 dispatch。 |
| NOTE 3 | `VERIFICATION.md:2119`、`:2139` | 「`executor.rs`（+959 行）」「`ui_smoke.mjs`（+84 行）」是 `git diff --stat` 的**改动总数**（955 增 + 4 删、83 增 + 1 删），净增是 +951 / +82；文件总行数 2706 / 1288 与实测一致，不影响结论。 |
| NOTE 4 | `musedesk-core/src/domain.rs:9-11`、`graph.rs:683-688` | `max_dispatches` 默认 24 与 `MAX_GROUP_TURNS = 24` 相等，而 `Fanout` 只加计数不查预算：一个 `group_chat` 节点（maxTurns 24）就能耗尽默认项目预算，后续节点被 `project.budget_exhausted` 停住（默认 maxTurns 12 也吃掉一半）。与 `bot_pool` 同款既有行为，文档未提。 |
| NOTE 5 | `executor.rs:1646-1652`、`p8_group_chat.rs:497` | `reworks` 把「导致耗尽的那一次 REWORK」也算进去，所以输出可以是 `maxReworks + 1`（测试：maxReworks=1 → reworks=2、rounds=2、verdict=rounds_exhausted）。与 `VERIFICATION.md:2127`「reworks += 1，超过 maxReworks → rounds_exhausted」一致，但消费方若按 `reworks <= maxReworks` 理解会不符。 |
| NOTE 6 | `executor.rs:2510-2545`、`:2548-2572`、`:2650-2676`、`:2576-2606` | `parse_verdict` / `parse_delegate` / `next_line_target` 都是「最后一条**可识别**行胜出」（`VERIFICATION.md:2127` 只写「读 VERDICT: 行」，未写多条时取最后一条）；`member_by_name` 用 `word.starts_with(name)` 取最长名字，`@AC` 这类非成员词会误配到名为 `A` 的成员（该点已在 `VERIFICATION.md:2194` 披露）。 |
| NOTE 7 | `p8_group_chat.rs:1307-1312`、`app.js:1194-1195`、`:1858-1871` | ① 测试里 `events_of(…, "node.cache_hit").iter().any(|_| true)` 等价于「集合非空」，只证明存在 cache_hit 事件、不校验它属于 `g`（鉴别力弱，但非恒真）；② UI 侧：`ins-group-mode` 在 `config.mode` 为非法字符串时 select 显示空白（无校验），`maxReworks` / `maxTurns` 输入框 clamp 后不回写显示值（输入 9 → 配置 4、框里仍是 9，重开才变 4）。 |

### 核查事实（逐项）

- **工作区与范围（通过）**：`git status --short` 9 个 M + 1 个 `??`（`rust/crates/musedesk-runtime/tests/p8_group_chat.rs`）；`git diff --numstat` 与 `VERIFICATION.md:2116-2139` 的描述逐条一致（`app.js` 124 增、`index.html` 20 增、`catalog.rs` 14 增、`domain.rs` 9/1、`graph_flow.rs` 3/2、`executor.rs` 955/4、`ui_smoke.mjs` 83/1、`VERIFICATION.md` 47、`rust/README.md` 27）；`rust/apps/desktop/src/main.rs` 无 diff（`VERIFICATION.md:2146`「本轮未改 main.rs / 壳层」成立）。
- **行号核对（全部命中，0 错位）**：`executor.rs` :159 `MAX_GROUP_REWORKS = 4`、:161 `MAX_GROUP_TURNS = 24`、:441 `NodeKind::GroupChat => self.run_group_chat(…)`、:1330 `fn run_group_chat`、:1900 `fn group_turn`、:1932 `fn group_decide`、:2441 `fn render_group_transcript`、:2706 文件末行（10 个 helper 2441 / 2481 / 2493 / 2502 / 2510 / 2548 / 2576 / 2610 / 2650 / 2681 一一对上）；`app.js` :683 / :700 / :765 / :1016 / :1037 / :1053 / :1059 / :1092 / :1192 / :1310 / :1853 逐行 `sed -n` 命中；`index.html:188` `#ins-group-row`。文件行数 `app.js` 1954 / `index.html` 256 / `ui_smoke.mjs` 1288 / `executor.rs` 2706 / `p8_group_chat.rs` 1354 全部实测一致。
- **行尾与哈希（通过）**：`app.js` CRLF=0 / 1954 LF（64,327 B，sha256 `e8c98921e2f030b08942068dc91a4616aec1bd137eec1dd003e20de989948795`）、`index.html` 0/256（13,789 B）、`executor.rs` 0/2706（110,466 B，sha256 `3fb964eb28e6c4cd25f0c33865004f5e6e1da06fcc1906866a85943846e05ef6`）、`p8_group_chat.rs` 0/1354（54,141 B）、`REVIEW.md` 0/3046（追加前）；`ui_smoke.mjs` 1288 CRLF、`VERIFICATION.md` 2194 CRLF、`rust/README.md` 1741 CRLF——与交代一致。
- **留档与备份（通过）**：`verify-shell/executor.rs.p835.bak` 110,466 B、`app.js.p835.bak` 64,327 B 的 sha256 与仓库现文件**完全相同**（对照后恢复到位）；`verify-shell/` 下 p835 相关只有这 5 个文件（无 `p835_real.out`、无真壳截图），与「真壳未执行」自述一致。
- **runtime / core 测试（通过，独立复跑）**：`cd rust && cargo test --offline -p musedesk-core -p musedesk-runtime --config 'source.tuna.registry="sparse+https://mirrors.tuna.tsinghua.edu.cn/crates.io-index/"'` → `0 / 35 / 1 / 23 / 13 / 4 / 26 / 13 / 29 / 13 / 0 / 0`（graph_flow 35、p2_parity 23、p3_flow 13、p5_graph_edit 4、p6_pool 26、p7_kinds 13、**p8_group_chat 29**、runtime_flow 13，doc 0/0），与 `verify-shell/p835_test.out` 逐项一致；`p8_group_chat.rs` 29 个 `#[test]`、`group_chat_config_errors_fail_on_the_first_attempt` 16 个用例、`group_chat_catalog_default_config_matches_the_executor` 9 键断言均数过对上。
- **UI smoke（通过，独立复跑）**：`node rust/scripts/ui_smoke.mjs` → `256 passed, 0 failed, 256 total`（exit 0）；`verify-shell/p835_smoke.out` 末行同值，`grep -c "PASS P8.35"` = **34**（源码 `ok("P8.35` 调用点同为 34：846…920 逐条数过）。
- **对照实验（E5 独立重做通过；E1–E4 按断言反推一致，未复跑）**：临时副本删掉 `memberBotIdsOf` 的 `group_chat` 分支 → `254 passed, 2 failed`，红名 `P8.35: memberBotIds picks up the group members`、`P8.35: memberBotIds after save still bot-1 + bot-2`，与 `VERIFICATION.md:2155` 逐字一致；另做一组自选对照（`maxReworks` clamp `Math.min(4→9)`）→ `255 passed, 1 failed`（`P8.35: maxReworks clamps to 4`），证明 clamp 断言有鉴别力。E1/E2/E3/E4 因「不得改仓库源码」未复跑，但按断言反推的红名集合与声明完全吻合：E1（`parse_verdict` 恒 pass）必红 6 条 = `max_reworks_is_clamped_to_four` / `reviewer_without_verdict_fails_open` / `rework_from_a_later_member_skips_the_earlier_ones` / `rework_restarts_from_rework_from_then_passes` / `rounds_exhausted_after_max_reworks` / `unknown_verdict_word_fails_open`；E2（删主循环 `if turns > 0 { Fanout }`）必红 11 条 = 全部断言 `exec.state.dispatches` 的 11 个测试（委派那条因委派分支另有一次 `Fanout`（`:1698`）仍为 2、config error 那条仍为 1，故都不红）；E3（`mention_target` 恒 None）必红 2 条；E4（`parse_delegate` 恒 None）必红 4 条。
- **构建（通过，独立复跑）**：`cargo check --offline -p musedesk-desktop` → `Finished dev profile [unoptimized + debuginfo] target(s) in 4m 19s`，无 error、无 warning（本机比声明的 3m37s 慢，结论一致）。
- **生成器与文档一致性（通过）**：用 `ast` 取出 `verify-shell/p835_docs.py` 的 `round_section` / `gap_bullet` / `readme_section`，CRLF→LF 归一后做 `in` 检查：前者在 `VERIFICATION.md` 为 True、`readme_section` 在 `rust/README.md` 为 True——三段落与文档逐字一致，没有上轮那种「生成器留旧句」的漂移。
- **核心逻辑审查（除发现表外均通过）**：成员去重 → unknown / disabled 进 `skipped` → 全不可用 config error（`:1375-1390`）；`mode` 三值校验、`leadBotId` / `reworkFrom` 必须是可运行成员、`decider` / `reviewer` 必须 enabled（16 例 config error 全是 `NodeFail::config`、首 attempt 不重试，`:1392-1484`）；`maxReworks` 默认 3 上限 4（`:1453-1457`）、`maxTurns` 默认 12 clamp 1..=24（`:1458-1462`）；dispatch 记账对得上：节点自身 1 次 + 每个 `turns > 0` 的 turn 一次 `Fanout extra:1`（`:1544-1558`）+ 委派 `:1698-1708` + 决策 `:1815-1825`，所以 `dispatches == turns`（测试 3 / 2 / 24 / 5 / 15 / 6 / 4 全覆盖），重试每 attempt 重计（`:1192` 4 = 2×2）；`poll_cancel` 在每 turn 前（`:1539`）、委派前（`:1693`）、决策前（`:1810`）且都排在 `Fanout` 之前，取消走 `NodeFail::config` 不重试；`ok_turns == 0` → retryable（`:1870-1879`），`cacheable` 对 `failed > 0` 不缓存（`:2350-2355`，测试 :1244 两个分支都覆盖）；委派只在非审核 turn（审核分支三条路径都 break / continue，走不到 `:1672`），白名单空 = 任意 enabled，目标须 enabled 且未撞 maxTurns，四种拒绝都记 warning + `node.group_delegate skipped` 事件；`parse_verdict` 容忍 `-` / `**` / `>` / `#` 装饰与全角冒号、大小写不敏感、认 `pass|ok|通过` 与 `rework|revise|打回|返工`，`REWORK | 原因` 的 reason 去 `|` / `：` / `-` 前缀；`@` 后紧跟标点得空词 → `member_by_name("")` 返回 None；`parse_delegate` 空 task 跳过；`group_turn` 空回复 → `Err("empty reply")` 记 failed 且不落 artifact（测试 :1171 断言 artifacts=1）；`render_group_transcript` 对 failed 条目渲染 `（未回复：…）`（测试 :1154 断言）。
- **UI ↔ config 映射（通过）**：9 个字段一一对应，且与 `catalog.rs` 默认值、executor 读取键三者同集合——`ins-group-mode`→`mode`、`ins-group-lead`→`leadBotId`、`ins-group-decider`→`deciderBotId`、`ins-group-reviewer`→`reviewerBotId`、`ins-group-rework-from`→`reworkFrom`、`ins-group-max-reworks`→`maxReworks`（clamp 0..4，与 `MAX_GROUP_REWORKS=4` 一致）、`ins-group-max-turns`→`maxTurns`（clamp 1..24，与 `.clamp(1,24)` 一致）、`#ins-group-bots`→`botIds`、`#ins-group-delegates`→`delegateBotIds`；空值经 `setCfgField`（`app.js:1001-1006`）`delete cfg[key]` 删键（smoke :920 断言 `!("maxReworks" in config)`）；`memberBotIdsOf` 分支把 `botIds` + `lead` / `decider` / `reviewer` 并入成员（`app.js:682-691`）；`addNode` 默认取 enabled 前两只作成员、第三只作 reviewer（只有两只时 reviewer 留空）、`reworkFrom` = 第一成员（`app.js:766-773`），与 smoke :852-854 断言一致；`domain.rs` 端口（`task` / `context` → `out` Text + `transcript` Json）、`catalog.rs` 9 键默认值、`graph_flow.rs` 计数 15 三者互相一致（`graph_flow` 35 passed 佐证）。
- **披露诚实（通过）**：`VERIFICATION.md:2146`、`:2194` 与 `rust/README.md` 均明确写「真壳验收未执行 / NOT executed」「group_chat 未在真站 muse.ai 跑」，并列出未搬项（Jev 分类器、多 provider second opinion、云电脑 / Composio / Inbox / Departments / swarm）与限制（`@mention` / `NEXT:` 为子串匹配、委派 thread 无群聊记录、`delegateBotIds` 空 = 任意 enabled、`maxTurns` 含决策 / 委派 turn、`verdict` 只认两个词、`failed > 0` 不缓存、`transcript` 端口与 UI 展示范围）——与代码事实逐条相符，没有把未跑写成通过；遗漏项见发现表与 NOTE 1 / 2 / 4。
- **只读声明**：本轮只写 `REVIEW.md`；临时目录副本 `%TEMP%/p835_cf_*` 跑完已 `rm -rf`；`verify-shell/` 下留档文件未触碰。

### 必须修改项（若有）

1. （中）`executor.rs:1491-1504` `round_sequence`：reviewer 在成员列表中间 / 首位时静默丢成员。建议改成「先按 `start` 走完整环，再把 reviewer 挪到队尾」（reviewer 不在成员里时行为不变）：
```rust
let mut q: VecDeque<String> = (0..n).map(|k| member_ids[(start_idx + k) % n].clone()).collect();
if let Some(rv) = &reviewer_id {
    if let Some(pos) = q.iter().position(|m| m == rv) {
        q.remove(pos);
    }
    q.push_back(rv.clone());
}
```
   这样 `botIds=[A,B,C]` + `reviewerBotId=B` 的一轮是 `[A, C, B]`（三人各说一次、审核收尾），`reviewerBotId=A` 是 `[B, C, A]`；建议同时补一条 `group_chat_reviewer_in_the_middle_still_lets_every_member_speak`（断言 `bot_order() == [a, c, b]`、`turns == 3`、`verdict == "pass"`）。若确定保留「到 reviewer 为止」语义，则至少在被截掉的成员上记一条 warning，并在 `VERIFICATION.md:2126` 写明「reviewer 之后的成员本轮不发言」。
2. （低）`executor.rs:1982`：`group_decide` 把 dispatch 失败吞成 `None`。建议让它返回 `(Option<usize>, bool)`（第二个是「这次 dispatch 失败」），外层失败时 `failed_turns += 1`，这样 `failed` 能反映路由失败、`cacheable` 不会把降级结果缓存、`turns` 也与 `ok + failed` 口径一致；最低限度要在 `VERIFICATION.md` / README 写明 auto 模式下 `turns` 含决策 turn 而 `ok` / `failed` 不含。
3. （低）`executor.rs:1569-1582`：长上游 context 会把 `## 群聊记录` 挤出 4000 字窗口。建议把上游 `ctx_text` 也截断（例如 `truncate_chars(ctx_text.trim(), 1200)`），或把 `## 群聊记录` 放到 `## 上游输入` 之前，保证 `tail_chars` 的尾部截断真有东西可留。
4. （低）`index.html:202` 与 `app.js:1053-1057`：标签「按勾选顺序发言」与实现（文档顺序）不符。二选一：把标签改成「群聊成员（按 Bot 列表顺序发言）」（零风险一行），或让 `syncGroupBots` 按勾选先后维护顺序。
5. （低）`VERIFICATION.md:2116` 与 `:2194`：`transcript` 端口的描述与 `extract_port` 实际不符——端口值只是 turn entry 数组（`round` / `botId` / `name` / `role` / `kind` / `status` / `text`），`verdict` / `rounds` / `reworks` / `turns` 在 `runs.<id>.output` 顶层。建议改成「`transcript` 端口 = 逐 turn entry 数组（可直接喂 `merge_vote` / `merge_concat` 的 `candidates`：entry 带 `text` / `botId` / `status`，failed 条目会被 `candidate_texts` 跳过）；`verdict` / `rounds` / `reworks` / `turns` 在节点 output 顶层」，或另开一个 `verdict` 输出端口。

### 结论

**FAIL**（高 0 / 中 1 / 低 4；NOTE 7）——功能面（29 条 runtime 测试、34 条 smoke 断言、5 组对照、构建、行号 / 行数 / 行尾 / 哈希、生成器与文档一致、真壳未验证披露）全部实测对上、无一处虚报；扣分集中在 `round_sequence` 一个真实状态机缺陷（reviewer 在成员中间时静默丢成员，无测试覆盖、无 warning）以及四处低（决策 bot 失败不计 `failed` 导致 `cacheable` 误判、长上游 context 挤掉群聊记录、UI 标签与勾选顺序不符、`transcript` 端口文档描述与 `extract_port` 不符）。第 1 条是十几行定点修复 + 一条回归测试，2–5 条都是一两行改动或纯文档修正；改完复跑 `cargo test --offline -p musedesk-core -p musedesk-runtime`（加了回归测试后 p8_group_chat 应为 **30**，其余不变）与 `node rust/scripts/ui_smoke.mjs`（256 passed，若改标签/顺序断言则为相应条数）即可闭合。

## rev53：P8.35 rev52 修订增量复审

### 独立复检（rev52 五条必须修改项）

- 结论：**PASS WITH NOTES**（高 0 / 中 0 / 低 0；NOTE 5）——rev52 的 1 中 4 低全部闭合，且没有引入新缺陷。
- 独立复跑（仓库内，源码未动）：`cargo test --offline -p musedesk-core -p musedesk-runtime` → `0 / 35 / 1 / 23 / 13 / 4 / 26 / 13 / 32 / 13 / 0 / 0`（与 `verify-shell/p835_test3.out` 12 行 `test result` 逐项一致）；`cargo test --offline -p musedesk-runtime --test p8_group_chat` → **32 passed**；`node rust/scripts/ui_smoke.mjs` → **256 passed, 0 failed, 256 total**（`p835_smoke2.out` 里 `PASS P8.35:` 实数 34 条）；`cargo check --offline -p musedesk-desktop` → `Finished dev profile … in 3m 32s`、exit=0。
- 三组 F 对照在**系统临时副本**上独立重做（`%TEMP%\rv53\rust` 由 `shutil.copytree(ignore="target")` 拷出，`CARGO_TARGET_DIR` 指向 `%TEMP%\rv53\target`，跑完整目录删除，仓库 `executor.rs` 与 `verify-shell/executor.rs.p835.rev52.bak` `cmp` 相同 111,468 B）：
  - F1（`round_sequence` 换回「到 reviewer 为止」）→ **30 passed / 2 failed**：`group_chat_reviewer_in_the_middle_still_lets_every_member_speak`（`left: Some(2) right: Some(3)`）、`group_chat_rework_from_a_later_member_rotates_the_round_start`（`left: Some(5) right: Some(6)`）；
  - F2（`Err(e) => return (None, Some(e))` → `Err(_e) => return (None, None)`）→ **31 passed / 1 failed**：`group_chat_decider_turn_failure_is_counted_and_fails_open`；
  - F3（context 换回上游在前且不截断）→ **31 passed / 1 failed**：`group_chat_long_upstream_context_keeps_the_transcript_in_the_prompt`；
  - 副本还原后 **32 passed**。红名与 `p835_cf_F{1,2,3}.out` 留档逐条一致。
- 审查范围：`executor.rs:1489-1515`（`round_sequence`）、`:1517-1901`（turn 循环 + `ok_turns` / `failed_turns` 记账）、`:1795-1875`（auto 分支控制流）、`:1908-1995`（`group_turn` / `group_decide`）、`:2358-2366`（`cacheable`）、`:2452-2717`（10 个 helper）；`tests/p8_group_chat.rs:1-31`（模块头）、`:439-485`、`:784-853`、`:1196-1218`、`:1381-1536`（三组新测试 + 不缓存半段）；`musedesk-core/src/{graph.rs:402-413,prompt.rs:1-12,68-72,domain.rs}`；`ui/{index.html:188-206,app.js:672-1070}`；`VERIFICATION.md:2111-2200`、`rust/README.md:1554-1590`、`verify-shell/{p835_docs.py,p835_cf_rev52.py,p835_cf_F1.out,p835_cf_F2.out,p835_cf_F3.out,p835_test3.out,p835_smoke2.out,p835_check_rev52.log}`。只读仓库：唯一写入为本 `REVIEW.md`（第 2 行 `<!-- rev: p8.35-group-chat -->` → `<!-- rev: p8.35-group-chat rev2 -->`，末尾追加本节，纯 LF）。

### 必须修改项逐条复核

| # | rev52 原条目 | 现状（实测） | 判定 |
| --- | --- | --- | --- |
| 1（中） | `round_sequence` 在 reviewer 是中间 / 首位成员时静默丢成员 | `:1492-1505` 现为「先按 `start` 走完整环 `(0..n).map((start_idx + k) % n)`，再 `q.remove(pos)` + `push_back(rv)`」，reviewer 不在成员里时同样追加到末尾；`botIds=[A,B,C]` + reviewer=B → `[A,C,B]`、reviewer=A → `[B,C,A]`；新测试 `:1382` 两场景断言 `bot_order()`、`turns==3`、`verdict=="pass"`、`transcript[2].kind=="review"`、`transcript.len()==3`、`dispatches==3`；原 `…skips_the_earlier_ones` 改名 `…rotates_the_round_start`（`:440`）并把断言改成 `[A,W,C,W,A,C]` 六人轮（`turns 5→6`、`calls_for(策划)==2`、`tr[3]/[4]/[5]`） | **已闭合**（独立 F1 对照 2 红复现，两处断言值逐个对上） |
| 2（低） | `group_decide` 把 dispatch 失败吞成 `None` | `:1942-1995` 返回 `(Option<usize>, Option<String>)`，`:1992` `Err(e) => return (None, Some(e))`；调用点 `:1827-1839` `failed_turns += 1` + warning `decider {dec} turn failed: {err}; fell back to round-robin` + 事件 `node.group_decider` + `continue`；`:1841` 跑完的决策 turn（含 `parse_choice` 返回 `None` 的 fails open）`ok_turns += 1`；三条记账路径（成员 `:1548/:1600/:1611`、委派 `:1701/:1731/:1742`、决策 `:1818/:1828/:1841`）逐条核对，`turns == ok + failed` 在每一条上成立 | **已闭合**（独立 F2 对照 1 红复现；新测试断言 `turns=5 / ok=4 / failed=1` 且显式 `turns == ok + failed`） |
| 3（低） | 长上游 context 把 `## 群聊记录` 挤出 4000 字窗口 | `:1563-1575` 现为 `## 群聊记录`（`render_group_transcript(…, MAX_ARTIFACT_CHARS − 240)` = 3760，`tail_chars` 留最新 turn，前缀「…（前文省略 N 字）」≈15 字）在前、`## 上游输入`（`truncate_chars(…, 1200)`）在后；`assemble_prompt`（`prompt.rs:69`）对 context 产物**保头**截 `MAX_ARTIFACT_CHARS` = 4000，实测前缀 8 + ≤3775 + 2 + 8 = **≈3793 < 4000**，`## 群聊记录` 与 `## 上游输入` 两个标题都在窗口内，被切掉的是上游正文尾部 | **已闭合**（独立 F3 对照 1 红复现；新测试断言 `第一轮的话` 在第二位成员 prompt 中、两标题位置 `i_tr < i_up`） |
| 4（低） | `index.html` 标签「按勾选顺序发言」与实现不符 | `index.html:202` =「群聊成员（按 Bot 列表顺序发言）」；`syncGroupBots`（`app.js:1053-1057`）用 `document.querySelectorAll("#ins-group-bots input:checked")` 取**文档顺序**，`fillGroupBotChecks`（`:1037-1051`）按 `b` 列表顺序 append checkbox，两者一致；全仓 `grep 按勾选顺序` 0 命中 | **已闭合** |
| 5（低） | `transcript` 端口文档描述与 `extract_port` 不符 | `VERIFICATION.md:2116`、缺口 bullet `:2199`、`rust/README.md:1556-1559` 三处均为「端口值 = 逐 turn entry 数组（`round`/`botId`/`name`/`role`/`kind`/`status`/`text`，审核条目另带 `verdict`/`reason`，失败条目带 `error`）；`verdict`/`rounds`/`reworks`/`turns`/`ok`/`failed`/`delegations`/`skipped`/`warnings` 只在节点 output 顶层」；`graph.rs:402-413` `extract_port` 对 `transcript` 取 `output["transcript"]`（数组）、对 `out` 取渲染文本，与文档逐字对应 | **已闭合** |

### 发现表

| 严重度 | 位置 | 事实 | 依据 |
| --- | --- | --- | --- |
| — | — | 无高 / 中 / 低（rev52 的 1 中 4 低全闭，未发现新缺陷） | 见下「核查事实」与「NOTE」 |

### 核查事实

- **控制流（`continue` 落点）**：`:1827-1839` 的 `continue` 与 `:1801` / `:1821` 的 `continue` 都位于 `loop {`（`:1517`）内、`if let` / `match` 之外，目标是外层 turn 循环；决策失败后 `pending` 顺序不变，下一拍从队首取人 = 退回轮转。`:1797-1802` 的 `turns >= max_turns` 分支 `continue` 后，下一拍在 `:1524` 以 `max_turns` 收尾，不会空转（`pop_front` 先发生）。
- **「all turns failed」判定未被绕过**：`ok_turns` 确实把决策 turn 算进去了，但 `:1778` 的 `if text.is_empty() { continue; }` 在 `:1795` 的 auto 块**之前**，且 `group_turn` 对空回复返回 `Err("empty reply")`（`:1929-1931`），所以「全部成员 / 委派 turn 失败」时决策块不可达、`ok_turns` 恒为 0 → 仍走 `:1878-1887` 的 retryable；`group_chat_all_turns_failed_is_retryable`（`:1197`，断言 `Failed` / `attempt==2` / `all 2 turn(s) failed` / `dispatches==4` / 1 条 `node.retrying` / `output.is_none()`）保持绿。
- **`round_sequence` 边界**：`start` 用 `position(…).unwrap_or(0)`，`lead_id` / `rework_from` 在 `:1417` / `:1445` 已被校验必为成员，所以 `unwrap_or(0)` 不可达；reviewer 在成员里 → `remove` + `push_back`（不重复、`len == n`），不在成员里 → 追加（`len == n + 1`，`group_chat_reviewer_outside_members_speaks_last` 绿）；`member_ids` 在 `:1378` 已去重。rework 第二轮 `round_sequence(&rework_from)` 走完整环，与 `…rotates_the_round_start` 断言一致。
- **「不缓存」断言非空跑**：`group_chat_decider_turn_failure_is_counted_and_fails_open` 第二段把图从 1 节点换成 2 节点（`g` + `z`）——`load_state`（`:245-249`）因 `st.runs.len() != graph.nodes.len()` 返回 `None`（等价于丢掉 `state.json`），而 `cache.json` 按 `project_id` 载入不受影响；`runner2.calls_on("g") == 5` 证明节点确实重新派发、第一跑的 `failed:1` 结果没进缓存，且 `cacheable`（`:2361-2366`）只在 `failed == 0` 时 `insert`。
- **新测试非恒真**：三条新测试在 F1/F2/F3 变异下各自变红（红名 + `left/right` 值已核对），断言读的都是 `SeqRunner` 真实调用序列（`bot_order()` / `calls_for()` / `calls_on()`）与 `state.runs["g"].output` / `state.dispatches`，没有「常量 == 常量」式断言；`turns == ok + failed` 那条由输出实际字段计算（`5 == 4 + 1`），不是硬编码恒等式。
- **文档与生成器**：`verify-shell/p835_docs.py` 三块文案与文件逐字一致（`round_section in VERIFICATION: True`、`gap_bullet in VERIFICATION: True` 且到 EOF、`readme_section in README: True`）；`VERIFICATION.md` 2200 行、`rust/README.md` 1753 行，**全 CRLF**（bare LF = 0）；`REVIEW.md` 本节追加后仍全 LF。
- **行号 / 行数 / 计数**：`executor.rs` 2717 行（`run_node` 分派 `:441`、`run_group_chat` `:1330`、`group_turn` `:1908`、`group_decide` `:1942`、helper `:2452–:2717` 共 10 个、`MAX_GROUP_REWORKS` `:159` / `MAX_GROUP_TURNS` `:161`）；`p8_group_chat.rs` 1536 行；`app.js` 1954 行（`memberBotIdsOf` 分支 `:683`、`NODE_ID_BASE` `:700`、`addNode` `:765`、`fillGroupBotSelect` `:1016`、`fillGroupBotChecks` `:1037`、`syncGroupBots` `:1053`、`syncGroupDelegates` `:1059`、`#ins-group-row` 显隐 `:1092`、回填 `:1192`、卡片 meta `:1310`、监听器 `:1853`）；`index.html` 256 行（`#ins-group-row` `:188`、标签 `:202`）；`ui_smoke.mjs` 1288 行；config error 用例实数 **16** 条（`:1106-1121`）。
- **`git diff --numstat`**：`REVIEW.md` 69/0、`VERIFICATION.md` 52/0、`rust/README.md` 38/0、`app.js` 124/0、`index.html` 20/0、`catalog.rs` 14/0、`domain.rs` 9/1、`graph_flow.rs` 3/2、`executor.rs` 966/4、`ui_smoke.mjs` 83/1，未跟踪 `p8_group_chat.rs` 1536 行；`cmp executor.rs verify-shell/executor.rs.p835.rev52.bak` 相同（111,468 B）。

### NOTE（不阻塞）

1. `executor.rs:1819-1822`：`let dec_bot = match self.bots.iter().find(…) { Some(b) => b, None => continue };` 在 `turns += 1`（`:1818`）与 `Fanout` 计费之后，若决策 bot 在运行中消失会推进 `turns` 却既不记 `ok` 也不记 `failed`——这是 `turns == ok + failed` 唯一还剩的破口。今天不可达（`decider_id` 在 `:1437` 经 `named_bot("decider", …)` 校验存在且 enabled，`self.bots` 在一次执行内不变），属潜在不一致；建议顺手改成 `None => { failed_turns += 1; warnings.push(…); continue; }`。
2. `ok` 的口径已从「发言成员数」变成「成功完成的 turn 数（含决策 turn 与委派 turn）」：`rust/README.md:1571-1572` 已写明「a decider turn counts in `ok` when it ran and in `failed` when its dispatch failed」，`VERIFICATION.md:2132` 机制表也点了，但 `:2119` 只列了返回 JSON 键名；下游若把 `ok` 当「发言人数」会偏大（新测试 `ok=4` 即 3 成员 + 1 决策）。
3. `tests/p8_group_chat.rs:4-5` 模块头仍写「when a `reviewerBotId` is set the round ends at the reviewer」——现在是「每成员各说一次、reviewer 收尾」，这句容易被读回旧的「到 reviewer 为止」语义；纯注释措辞，建议补半句「every member speaks once, the reviewer closes the round」。
4. `executor.rs:1492-1505`：`leadBotId == reviewerBotId`（或 `reworkFrom == reviewerBotId`）时起点被 `remove` 后挪到队尾，lead 从「开场」变「收尾」；`NEXT:` 路由不受影响（`next_line_target` 只看当前发言者），但这一组合既无测试也无 warning，属配置怪例，留作观察。
5. `executor.rs:1797-1802` + `:1524-1527`：auto 模式撞 `maxTurns` 会落两条 warning（`maxTurns=… before decider … could pick the next speaker` + `maxTurns=… reached before the group finished`）。既有行为、非本轮引入，记账与 `verdict = "max_turns"` 不受影响。

### 结论

**PASS WITH NOTES**（高 0 / 中 0 / 低 0；NOTE 5）——rev52 的 1 中 4 低全部闭合且逐条实测：`round_sequence` 改成「完整环 + reviewer 挪队尾」后中间 / 首位 reviewer 两场景都由新测试钉住（独立 F1 对照 2 红复现，断言值逐个对上）；`group_decide` 改为 `(Option<usize>, Option<String>)` 后 `turns == ok + failed` 在成员 / 委派 / 决策三条路径上成立、降级结果不再进缓存（独立 F2 对照 1 红复现）；context 改为 `## 群聊记录` 在前 + 上游截 1200 后，长上游不再挤掉最新 turn（独立 F3 对照 1 红复现）；UI 标签与 `syncGroupBots` 的文档顺序一致；`transcript` 端口三处文档与 `extract_port` 行为一致。全量 `0 / 35 / 1 / 23 / 13 / 4 / 26 / 13 / 32 / 13 / 0 / 0`、p8_group_chat 32 passed、smoke 256 passed、`cargo check -p musedesk-desktop` exit=0、文档生成器逐字一致、`VERIFICATION.md` / `rust/README.md` 全 CRLF、行号行数计数全部对上、`executor.rs` 与 rev52 备份字节相同（确认本轮未再动源码）。剩余 5 条 NOTE 都是观察项（决策 bot 缺失分支的潜在记账破口、`ok` 口径说明可再显式一句、测试模块头措辞、`lead == reviewer` 怪例、`maxTurns` 双 warning），不影响本轮结论。

## rev54：P8.36（拖拽连线 + 视频节点）审议

独立复跑环境：`E:/第二电脑/Muse desk/muse-desk/rust`，`cargo test --offline`、`node scripts/ui_smoke.mjs`；对照实验在仓库文件上就地打补丁、`finally` 从 `/tmp` 备份恢复，恢复后与 `verify-shell/*.p836.bak` 逐字节相同。全程只写 `REVIEW.md`。

### 核查事实（逐项，带行号/数字）

**A. 独立复跑**

1. `cargo test --offline`（exit 0）：`0 / 35 / 23 / 6 / 23 / 13 / 4 / 26 / 13 / 32 / 13 / 13` 全绿，与 `verify-shell/p836_test.out` 一致。`p8_video` **13 passed**；`video_site::tests` **6** 条（`submit_script_quotes_the_prompt_and_the_chosen_chip`、`poll_script_returns_a_plain_object_and_quotes_the_remote_id`、`download_script_stashes_the_bytes_on_window`、`task_from_maps_each_error_class`、`task_from_reads_the_live_snapshot`、`video_url_of_keeps_scheme_and_host_only`）；`video::tests` **5** 条（`size_keeps_the_aspect_and_stays_even`、`clip_filter_never_stretches`、`filter_graph_concats_every_clip`、`args_map_the_filter_and_audio`、`tkhd_dimensions_are_read_from_a_synthetic_mp4`）。
2. `node scripts/ui_smoke.mjs`：**326 passed, 0 failed, 326 total**；`PASS P8.36` 数得 **70** 条，`FAIL` 0 条；与 `verify-shell/p836_smoke.out` 一致。
3. 对照实验独立重做 2 组：
   - F2（`app.js` 删 `edgeVerdict` 的 `typesCompatible` 分支）：**322 passed, 4 failed, 326 total**；4 红为 `P5: type mismatch blocked locally (no update_project)`、`P5: type mismatch error shown`、`P8.36: a mismatched drop marks the target bad and the ghost red`、`P8.36: mismatch writes nothing and surfaces in the error bar`，与 `p836_cf_F2.out` 逐名一致。
   - F4（`executor.rs` 把 `recover_interrupted(now)` 换成空操作）：runtime 只有 `p8_video` **12 passed; 1 failed**，红名 `video_generate_restart_marks_unfinished_tasks_interrupted`（left `Processing` / right `Interrupted`），其余 runtime 套件仍绿；与 `p836_cf_F4.out` 一致。
   - 每组恢复后 `restored identical: True`；`cmp` 确认仓库文件与 `verify-shell/app.js.p836.bak`（80,983 B）、`executor.rs.p836.bak`（137,035 B）、`video.rs.p836.bak`（33,559 B）字节相同；`git status --short` 仍为 14 `M` + 4 `??`（`DESIGN-video.md`、`video_site.rs`、`video.rs`、`p8_video.rs`），无残留补丁。
4. 本机 `ffmpeg` / `ffprobe` 均不在 PATH —— 与文档「本机无 ffmpeg，真跑未验证」一致。

**B. 代码逐条**

- `domain.rs`：`VideoGenerate` :83、`VideoCompose` :85（在 `GroupChat` 之后）；`ALL: [NodeKind; 17]` :100（`VideoGenerate` :106、`VideoCompose` :107）；`as_str` :129/:130；`node_ports` :193 `video_generate` 入 `prompt:Text, firstFrame:Text, refImages:Json, context:Text` / 出 `video:Json, file:Text`，:199 `video_compose` 入 `clips:Json, audio:Text` / 出同上。
- `catalog.rs`：label :47/:48；`default_config` `video_generate` 9 键 :85（`botId, model, durationSec:8, aspect:"9:16", prompt, timeoutSec:600, pollMs:3000, busyRetries:3, maxRefImages:3`）、`video_compose` 5 键 :98；`is_executable` :35 走 `ALL.contains`。
- `executor.rs`：`run_node` 分派 :457-458；`run_video` :2023 起 —— config 校验 :2039、bot 存在且 enabled :2070/:2072、`task_id` 生成后 `recover_interrupted(now)` 调用 :2106 且逐条记事件 :2113；`backoff = poll_ms.max(1)` :2121、`deadline` :2122；submit 循环 cancel :2127-2138、`Busy && busy_left>0` 退避 :2150-2163（`sleep(backoff)` :2161、`backoff = (backoff*2).min(MAX_BUSY_BACKOFF_MS)` :2162）；poll 循环顺序 `Completed` :2182 → `Failed` :2185 → `poll_cancel` :2192 → `deadline` :2205（`Cancel` 远端 + `Failed` + `"timeout after Ns"` + 事件 + `NodeFail::retryable` :2220）→ `Poll` :2226；download `DOWNLOAD_RETRIES` :2267、`Io && dl_left>0` :2281、空字节 :2292、`mp4_dimensions` 兜底 :2300、`write_artifact_bytes(&self.project.id, node_id, &task_id, attempt, "mp4", &bytes)` :2308 → `artifacts/<safe(node_id)>-<safe(task_id)>-<attempt>.mp4`（store.rs:173）；`fail_video` :2354-2379（`retryable()` 决定 `NodeFail`）；`run_compose` :2383 起（缺 ffmpeg → `NodeFail::config("… ffmpeg not found ({ffmpeg})")`、非零退出 → 删 tmp + stderr 尾 400 字符 → config，:2488 `mp4_dimensions` 兜底、:2492 写产物）；`cacheable` :2988-2996 对两视频节点只在 `value["status"] == "completed"`；`compose_clips` :2934-2982 含 `Value::String` 分支（trim 空 → 空；`[`/`{` 开头且 `from_str` 成功且是 array/object → 递归；否则裸 clip 名）。
- `video.rs`：`compose_clip_filter` :768-780 —— contain :773 `scale=W:H:force_original_aspect_ratio=decrease,pad=…,setsar=1`、cover :776 `scale=W:H:force_original_aspect_ratio=increase,crop=W:H,setsar=1`，其它 fit → `Err`；grep `scale=` 仅 :773/:776 与测试断言 :907/:916/:917/:941，**全模块无裸 `scale=W:H`**；`compose_filter_graph` :784-804（n==0 报错、n==1 `[v0]null[vout]`、n>1 `[v0]…[vN-1]concat=n=N:v=1:a=0[vout]`）；`ComposeConfig::size()` :746-762（16:9 → `h*16/9`、否则 `h*9/16`、`even()` max(2) 奇数减 1）；`recover_interrupted` :511-526（只改非终态行 → `Interrupted` + `error="app restarted mid-task"` + `updated_at=now`，保留 `progress`，终态行不动，`changed` 非空才 save）；`b64_decode` :863；`mp4_dimensions` :682-697 + `find_box` :653-678（`tkhd` 末 8 字节 16.16，size==1 走 64 位 largesize，size==0 到 EOF）；常量 :27-48（`MAX_BUSY_BACKOFF_MS = 8_000` :42）；`task_id` :530。
- `video_site.rs`：所有脚本都是同步 IIFE 返回普通对象（`submit_script` :38-80、`poll_script` :85-132、`cancel_script` :135-148、`download_start_script` :153-179、`DOWNLOAD_READ_SCRIPT` :182），无 `async`/`await`；`task_from` :186-232 —— 仅当 `v["status"]` 不是字符串且 `error` 是字符串时映射 `{error:kind}`，否则按 status 映射（未知 → `Processing`），`progress … .min(100) as u8`，`error` 只在 `Failed` 时取；`video_url_of` :235-245 只留 `scheme://host` + `/video`；`ensure_video_page` :249-278（href 不含 `/video` 先导航 + 800 ms，再 400 ms 轮询到 20 s deadline）。
- `bot_cmds.rs`：`WebviewRunner::video` :1069-1104（Submit/Poll/Cancel → `video_eval`，Download 无 url → `Config`，否则 `video_download`）；`video_eval` :1106-1138 持 `account_turn_lock`（:1123）后 `activate_window → ensure_video_page → eval_value`；`video_download` :1140-1163（`download_start_script` → 每 400 ms 读 → `done` 时 `error` → `Io`，否则 `b64_decode`，空 → `Io("the video page returned 0 bytes")`，120 s 上限 → `Io("video download timed out after 120s")`）；`project_artifact_media` :270-296（`MAX_MEDIA_BYTES = 8*1024*1024` :275，`artifact_path` → 超限报错 → `fs::read` → `{name, mime, bytes, base64}`）；`main.rs` 注册命令。
- `app.js`：`edgeVerdict` :852-873（未知节点/未知端口/`!typesCompatible`/重复边 → bad，否则 ok），`connectPorts` :875-887 与 `dragVerdict` :928-940 都调它（:878 / :939）；`dragVerdict` 另拦同方向（:932）与自连（:938）；`onPortClick` :829-847 有 `portClickMuted` 早退（:831）；`DRAG_THRESHOLD = 6` :911；`onPortPointerDown` :942-969；`onDragMove` :977-996（过阈值才 `preventDefault` + 清 `linkFrom` + `port-dragging` + ghost）；`updateDragHover` :1004-1031（`elementFromPoint` → `.closest(".port")` → `dragVerdict`，清旧 `drop-ok/drop-bad`）；`drawGhost` :1033-1067（恒 out→in，`bad` 类）；`endDragCommon` :1069-1083；`mutePortClick` :1085-1090（`setTimeout 0` 复位）；`onDragEnd` :1092-1107 四分支（`!d.moved` → return 走 click；无 hover/none → 静默；bad → `editError` + `renderProject`；ok → 归一化 + `connectPorts`）；`onDragCancel` :1109-1112；`drawEdges` :1114-1157（每条边先 `edge-hit` 后 `edge-line`，两者都挂 `data-edge-index`，click 绑在 hit 上，含 `<title>`）；`videoProgressOf` :1179-1194；`clampCfgNum` :1262-1267；inspector 行显隐 :1354-1355、回填 :1481-1499；meta :1604-1614；进度条只 `video_generate` :1626-1638；端口按钮 :1673-1700；`MEDIA_MIME` :1783-1788、`openVideoArtifact` :1819-1849（先 revoke 旧 URL :1832-1835、`onloadedmetadata` 设 `aspect-ratio`）、`closePreview` :1851-1870（`pause` + `removeAttribute("src")` + `load()` + revoke 并置 null）；Esc 处理 :2325-2337（`wb.drag` 先 `onDragCancel`）。
- `index.html` / `style.css`：`#wb-ghost`、`#ins-video-row`、`#ins-compose-row`、`#wb-preview-stage` + `<video id="wb-preview-video">` 均在；`.edges path.edge-line{pointer-events:none}`、`.edges path.edge-hit{stroke-width:14;pointer-events:stroke}`、`.ghost-layer`/`.ghost-line`/`.ghost-line.bad`/`.port.drop-ok`/`.port.drop-bad`/`body.port-dragging`、`.preview-stage video{object-fit:contain}` 均在；`.port` 无 `touch-action:none`（已列缺口）。

**C. 文档核对**

- 行数/字节与文档一致：`video.rs` 971 行 33,559 B（5 单测）、`p8_video.rs` 945 行（13 tests）、`video_site.rs` 379 行（6 tests）、`executor.rs` 3347 行 137,035 B、`app.js` 2374 行 80,983 B、`index.html` 302 行、`style.css` 1564 行、`ui_smoke.mjs` 1626 行、`VERIFICATION.md` 2250 行、`rust/README.md` 1815 行、`DESIGN-video.md` 367 行 24,507 B。
- 行尾：`VERIFICATION.md` CRLF 2250 / bare LF 0；`rust/README.md` CRLF 1815 / bare LF 0；`DESIGN-video.md` CRLF 0 / LF 367；`REVIEW.md` CRLF 0；`ui_smoke.mjs` CRLF 1626 / bare LF 0；`app.js` CRLF 0。与约定一致。
- `VERIFICATION.md` 对照红数（F1 6 / F2 4 / F3 3 / F4 1）、smoke 数（326 / P8.36 70）、cargo 数、备份文件名与字节数均与实测一致；`rust/README.md` 的 `v-vt-xxxxxxxx-<attempt>.mp4` 与 `write_artifact_bytes` 实参（`node_id` 为 `v` 时）一致。
- `DESIGN-video.md` §8（:360-367）的偏差表与代码一致（校验范围、无 `transitionSec`、站点选择器在 `apps/desktop/src/video_site.rs`、产物名、`project_artifact_media` 8 MB、无 asset protocol、`compose_clips` 裸字符串）——唯 §8 未提 `default_config` 的「9 键 + 3 扩展」笔误（见发现表）。

### 发现表

| 严重度 | 位置 | 事实 | 依据 |
| --- | --- | --- | --- |
| 低 | `app.js:852-873` `edgeVerdict` | 不查自连：click 路径（`onPortClick` :846 → `connectPorts` :875）可提交同节点自环边（如 `video.video`(json out) → `video.refImages`(json in)，类型兼容），本地判 ok 并 `saveGraph`，后端 `validate` 才以 `Cycle` 拒，错误条显示后端文案而非本地「不能连自己」；拖拽路径由 `dragVerdict` :938 本地拦。不落盘、不丢数据 | `app.js:852-873, :875-887, :938, :747-753`；`graph.rs:101-124, :127-179`（`Cycle` :177） |
| 低 | `executor.rs:2179-2223` poll 循环 | 只把 `Completed`/`Failed` 当终态快照；`task_from`（`video_site.rs:211-217`）能产出 `Cancelled`/`Interrupted` 快照，进 poll 后既不 break 也不 fail，一直轮询到 deadline 再标 `Failed("timeout after Ns")`（retryable，自动重试会重投）。当前 `poll_script` 只返回 completed/failed/processing，真驱动下不可达 | `executor.rs:2182-2190, :2205-2223`；`video_site.rs:85-132, :211-217` |
| 低 | `executor.rs:2122, :2150-2163` | `deadline` 在 submit 循环前定，busy 退避 `sleep(backoff)` 不检查 deadline；`timeoutSec` 很小 + `busyRetries>0` 时最多超出约 Σ min(pollMs·2^k, 8000)（≤ 40 s）才进 poll 立刻判超时 | `executor.rs:2121-2122, :2150-2163`；`video.rs:42`（`MAX_BUSY_BACKOFF_MS = 8_000`） |
| 低 | `app.js:1179-1194` `videoProgressOf` | 正则 `/([a-z_]+) (\d+)%$/` 先于关键字分支；`fail_video` 事件文本 `failed: {kind}: {message}`（`executor.rs:2369`）若站点 message 尾恰为 `word NN%`（如 `code 30%`）会显示 `code 30%` 而非 `failed`；`composed` 分支（:1192）对只渲染 `video_generate` 进度条（:1626-1638）不可达；`submit busy, retrying` 事件（`executor.rs:2159`）不命中任何分支，会回退到更旧的 `submitted` | `app.js:1179-1194, :1626-1638`；`executor.rs:2159, :2369` |
| 低 | `VERIFICATION.md` 末「未验证/已知缺口（P8.36 后）」 | 括注称 `DESIGN-video.md` 写 `timeoutSec ≥ 30` / `pollMs ≥ 1000`，实际 `DESIGN-video.md:81` 已写 `pollMs ∈ [1, 60000]` / `timeoutSec ∈ [1, 1800]`，同文件 :362 亦以代码为准 —— 该描述对 DESIGN 现状过期 | `DESIGN-video.md:81, :360-367` |
| 低 | `DESIGN-video.md` | 自身小瑕：:65「9 键 + 3 扩展」而 `catalog.rs:85` 实为 9 键无扩展；两个 `## 8.` 标题（:344、:360）；:34 引 `bot_cmds.rs:1000`，`account_turn_lock` 现为 :1034 | 行号如上 |
| 低 | `ui_smoke.mjs:1219` 等 | `P8.36: a composed task renders no bar either` 结构性恒真（compose 卡片永不渲染 `.node-progress`，push 事件前后相同）；`dragPort`（:1078-1100）只发 `PointerEvent` 不发 `click`，`mutePortClick`（`app.js:1085-1090`）无断言覆盖 | `ui_smoke.mjs:1078-1100, :1215-1219`；`app.js:831, :1085-1090` |

### NOTE（不阻塞）

- 状态机出口齐全：config 错误发生在建行前；submit 错误 / busy 耗尽 / poll 失败 / 超时 / 取消 / download 失败都经 `fail_video` 或显式分支落盘并记事件；`save_video_task` 失败时返回 `NodeFail::retryable`，行留非终态，下次 `recover_interrupted` 收口，不会留下永久的「假 processing」。
- `recover_interrupted` 与新任务行同 id：`task_id` 含 `now` 与 `attempt`（`video.rs:530`），同毫秒同 attempt 才可能撞；调用点在 `task_id` 生成之后、新行 save 之前（`executor.rs:2106` vs `:2125`），撞了也只是新 queued 行覆盖 interrupted 行 —— 概率极低，可忽略。
- `cacheable` 不会把半成品当 completed：`status:"completed"` 只在完整字节写入后由 `run_video` / `run_compose` 构造；空字节走 `fail_video(Io)` 不进缓存。
- `compose_clips` 字符串分支：`[`/`{` 开头且 `serde_json::from_str` 成功且是 array/object 才递归，否则当裸 clip 名；clip 文件名恰为合法 JSON 对象字面量（如 `{"file":"a.mp4"}`）才会歧义，极怪例。
- `clampCfgNum`（`app.js:1262-1267`）：空串删键（走 executor 默认）；`"0"` 保留 0（`busyRetries` min 0，smoke 已断言）；`"abc"` → NaN → 删键；`"12abc"` → `parseInt` 12（非严格）。与 `VideoConfig::from_node` / `ComposeConfig::from_node` 范围一致（`video.rs:571-622, :713-742`）。
- `elementFromPoint` 与 `edge-hit` 14 px：`.edges` 在 `#wb-canvas` 中先于卡片绘制，卡片内 `.port` 在后同层 → 端口中心命中的是 `.port` 不是 `path.edge-hit`（smoke 的 9 项拖拽在 `placeCards` 布局下已走通）；此结论依赖 `#wb-edges` 保持在卡片之前的 DOM 顺序，若把 edges/ghost 挪到卡片之后就需重测。ghost 层 `pointer-events:none` 不参与命中。
- `project_artifact_media`（`bot_cmds.rs:270-296`）：`len > 8 MB` 拒、恰好 8 MB 允许（base64 后 ~10.7 MB 过 IPC，设计如此）；`artifact_path` → `safe_artifact_name` 拒 `/ \ .. :` 且 `is_file()`；`project_id` 未单独校验，与既有 `project_artifact_text` 同模式。
- `b64_decode`（`video.rs:863`）与 `mp4_dimensions`（`video.rs:682-697`）：`tkhd` 取末 8 字节 16.16 定点；`size==1` 走 64 位 largesize、`size==0` 到 EOF；`moov` 在文件尾的大文件整段读入内存（文档已列缺口）。
- `video_eval` 持 `account_turn_lock`（`bot_cmds.rs:1123`）—— 每号串行，与设计一致；`video_download` 400 ms 轮询 / 120 s 上限（:1150-1162）。
- 验证环境：本机无 ffmpeg/ffprobe，`video_compose` 真跑与 `video_site.rs` 选择器真站验收均未执行，文档已如实列在「未验证 / 已知缺口」，不构成虚报。

### 必须修改项（若有）

无。

### 结论

**PASS WITH NOTES** —— 高 0 / 中 0 / 低 7。

理由：两套测试独立复跑与文档数字逐项一致（cargo `0/35/23/6/23/13/4/26/13/32/13/13` 全绿；smoke 326/0/326，`PASS P8.36` 70 条），F2（4 红）与 F4（1 红）独立重做红名与留档完全一致且无残留补丁；关键实现点（`edgeVerdict` 唯一判定、`onDragEnd` 四分支、`compose_clip_filter` 无裸 `scale`、`recover_interrupted` 只改非终态、`task_from` 只在无 `status` 时映射错误类、`video_eval` 持锁、8 MB 上限、`closePreview` 释放 URL）逐条与文档相符；未发现语义缺陷、崩溃路径、静默错数据或文档虚报。7 条低级别问题均为：click 路径自环缺本地拦截（后端仍拦、不落盘）、poll 对 cancelled/interrupted 快照不终态（真驱动不可达）、submit 退避不看 deadline（只多等）、进度条正则边界与 `composed` 分支不可达、以及 3 处文档/测试小瑕（VERIFICATION 对 DESIGN 的过期括注、DESIGN 自身笔误、smoke 一条结构性恒真断言 + `mutePortClick` 未覆盖）。均不阻塞。

## rev55：P8.36（rev54 的 7 条低级别 NOTE 收尾）审议

独立审议者：general-purpose sub-agent（只读，未改仓库文件；评审期留档 `verify-shell/rev55_*.out` / `rev55_*.log` / `rev55_diff_before.patch`）。审议对象：工作区未提交 diff（7 文件，+264/−30 起），文件：`rust/apps/desktop/ui/app.js`、`rust/crates/musedesk-runtime/src/executor.rs`、`rust/crates/musedesk-runtime/tests/p8_video.rs`、`rust/scripts/ui_smoke.mjs`、`DESIGN-video.md`、`VERIFICATION.md`、`rust/README.md`。

### 核查事实

- **NOTE 1（自连）**：`app.js:857` 在节点存在性检查后加 `if (from.node === to.node) return { verdict: "bad", reason: "不能连自己" }`；`dragVerdict`（:929-941）删重复判定、直接 `edgeVerdict(from, target)`；同方向端口仍先由 `to.dir === d.dir` 拦。自连判定在类型检查之前，「同节点 + 类型不匹配」报 `不能连自己`，`VERIFICATION.md` 已注明。
- **NOTE 2（poll 终态）**：`executor.rs:2211-2225` 新增 `matches!(task.status, VideoStatus::Cancelled | VideoStatus::Interrupted)` → `fail_video(VideoError::Config(...))`（`Config.retryable() == false`，不重试）；`:2276` sleep 条件改 `!task.status.is_terminal()`。
- **NOTE 3（busy 退避 deadline）**：`deadline` 仍在 `:2122`（`timeout_sec ∈ 1..=1800` 由 `video.rs:587-592` 保证）；submit 循环顶 `:2142` 检查 deadline，busy 分支 `:2158-2178` `sleep(min(backoff, remaining))`；`video_timeout`（`:2399-2424`）与旧 poll 超时块逐句等价（Cancel → `Failed` + `timeout after Ns` → `save_video_task` → `node.video_task` 事件 → `NodeFail::retryable`）。正常 submit 第一次循环距 deadline ≥ 1 s，不误伤。
- **NOTE 4（`videoProgressOf`）**：`app.js:1188-1194` 顺序 `completed:` → `interrupted` → `submit busy` → `timeout|failed` → `cancelled`（评审后补，置于 `failed` 之后）→ `submitted` → 正则 `^\S+ ([a-z_]+) (\d+)%$`；删 `composed`。四条样例实测：`completed: file`→completed/100、`processing 40%`→processing/40、`submit busy, retrying: …`→busy/null（条宽 0%）、`failed: config: … 30%`→failed/null；`cancelled 40%`→cancelled/null；runtime 发出的全部 `node.video_task` 文本（`executor.rs:2113/2176/2190/2256/2349/2386/2419`）都有分支覆盖。
- **NOTE 5 / 6（文档）**：`VERIFICATION.md` 末条括注改为「`DESIGN-video.md` 已与实现同步（§10 / §11）」；`DESIGN-video.md` 标题序列 `## 8.`(:344) / `## 9.`(:355) / `## 10.`(:360) / `## 11.`(:369) 无重号，`:34` 为 `bot_cmds.rs:1034`（实测即 `fn account_turn_lock`），`:65` 为「（9 键）」（与 `catalog.rs:84-94` 一致）。
- **NOTE 7（smoke）**：新增断言均非恒真——点选自连带 `linkArmed` 前置；`mutePortClick` 在 `pointerup` 同任务内同步 `click` 必须被吞（`mutedNow && afterMute === null`），30 ms 后 `.click()` 能置 `linkFrom`；`busy`、`cancelled 40%`、`failed … 30%` 各一条；`composed` 事件那条改为「compose 卡片无进度条且 video 卡片仍显示 `failed`」；`ok(` 326 → 331，`PASS P8.36` 70 → 75。
- **独立复跑**：`cargo test --offline` → `EXIT=0`，计数 `0 / 35 / 23 / 6 / 23 / 13 / 4 / 26 / 13 / 32 / 15 / 13`（`p8_video` 15 passed，含两条新测试；`verify-shell/rev55_cargo_test.out`）；`node rust/scripts/ui_smoke.mjs` → `330 passed, 0 failed`（该次复跑在评审后补的 `cancelled` 断言之前；补后本地复跑为 **331 passed, 0 failed, 331 total**，`verify-shell/p836_smoke_rev55.out`）。
- **对照复跑**：G1 = 2 红（328/2，两条红均报 `Error: invalid graph: graph contains a cycle`）；G2 = 1 红（14/1，60.12 s，panic `poll-cancelled: spun to the 30s deadline instead of stopping (60.05s)`，`p8_video.rs:531`）；G3 = 1 红（14/1，8.58 s，panic `backoff overshot the 1s deadline: 8.508986s`）；每组 `restored identical: True`，跑后 `git diff --stat` 与 `git diff | sha256sum` 与跑前一致（`3877ed55…7424d`），`app.js` / `executor.rs` sha256 与 `.p836r55.bak` 相同。
- **换行**：`VERIFICATION.md` 2280/2280 CRLF、`ui_smoke.mjs` 1674/1674 CRLF、`rust/README.md` 评审时 17 行 LF（本轮新增段）→ 已统一为全 CRLF（1831 行）；`app.js` / `executor.rs` / `p8_video.rs` / `DESIGN-video.md` 全 LF。

### 发现表

| 编号 | 级别 | 文件:行 | 问题 | 处置 |
| --- | --- | --- | --- | --- |
| 1 | 低 | `VERIFICATION.md` NOTE 2 行 | 引 `executor.rs :2209-2227`，实际分支 `:2209-2225`（`:2226` 已是 `poll_cancel`） | 已改 `:2209-2225` |
| 2 | 低 | `VERIFICATION.md` G2 描述 | 写「2 次尝试 × 2 子例」，实测 panic 在第一子例即中止、第二子例未执行（60.12 s = 2 × 30 s） | 已改写 |
| 3 | 低 | `rust/README.md` 新增 17 行 LF | 工作区 CRLF 混用 | 已全文件统一 CRLF |
| 4 | 低 | `executor.rs:2269-2273` / `:2277` | poll 的 Busy 分支与正常轮询 `sleep(cfg.poll_ms)` 未被 deadline 钳制，最坏超期一个 `pollMs`（上限 60 s） | 不阻塞，记入 NOTE |
| 5 | 低 | `bot_cmds.rs:1085-1095` + `video_site.rs:135-147` | submit 阶段超时 `remote_id` 为空仍发 Cancel → 走 `video_eval`（提窗 + `ensure_video_page` 20 s 超时）并点页面上第一个停止按钮；per-account 锁保证不会误停别的任务 | 不阻塞，记入 NOTE |
| 6 | 低 | `ui_smoke.mjs:1251` / `:1260` | `compose cards carry no progress bar` 仍结构性恒真；`instead of falling back to an older submitted` 措辞不准（旧代码会显示 `interrupted`） | 标题已标注 invariant / 改为 `older event` |
| 7 | 低 | `app.js` `videoProgressOf` | 无 `cancelled` 分支：`vt-xxx cancelled 40%` 会短暂显示 `cancelled 40%`（随后被 `failed: …` 覆盖） | 已加 `cancelled` 分支（置于 `failed` 之后）+ 1 条 smoke 断言 |

### NOTE（不阻塞）

- `video_timeout` 未设 `task.updated_at`（与旧 poll 超时块一致；`fail_video` 会设），无行为差异。
- poll 侧 `sleep(cfg.poll_ms)` 未按 `remaining` 钳制（发现表 4）：循环顶 deadline 检查保证不空转，最坏超期一个 `pollMs`；如需完全收紧可照 `:2158-2178` 的写法改成 `sleep(poll_ms.min(remaining))`。
- `video_timeout` 在 submit 阶段（`remote_id == None`）仍发 Cancel（发现表 5）：建议后续 `if task.remote_id.is_some()` 才发，或 submit 分支单独收尾。
- G3 panic 里的耗时数值随运行波动（本轮 `8.5110026s` / 复审 `8.508986s`），计时类断言属正常。

### 必须修改项（若有）

无。

### 结论

**PASS WITH NOTES** — 高 0 项、中 0 项、低 7 项（其中 6 项已在本轮顺手修掉，剩 4/5 两条记入 NOTE 作为后续）；rev54 的 7 条 NOTE 全部真实落地，全量 Rust 测试与 smoke 独立复跑全绿，三组对照独立复现 2/1/1 红且工作区前后一致。

## rev56：P8.36（M4 真站验收 → 站点脚本 v2）审议

独立审议者：general-purpose sub-agent（只读，未改仓库文件；评审期留档 `verify-shell/rev56_cargo_test.out` / `rev56_smoke.out` / `p836_cf_G1..G3.out`）。审议对象：工作区未提交 diff（5 文件，+303/−133，branch main），文件：`rust/apps/desktop/src/video_site.rs`、`rust/apps/desktop/src/bot_cmds.rs`、`DESIGN-video.md`、`VERIFICATION.md`、`rust/README.md`。本轮按指示**没有**启动 `MuseDesk.exe`、没有访问 muse.ai，真站部分只做留档核对。

### 核查事实

- **改动面**：`git --no-pager diff --stat` = `DESIGN-video.md 23` / `VERIFICATION.md 50` / `rust/README.md 36` / `bot_cmds.rs 7` / `video_site.rs 320`（+303/−133），工作区仅这 5 个文件被改（`git status --short` 5 条 M）。跑前 `git diff | sha256sum` = `60d8dcb6…bc46f`。
- **脚本同步性**：`video_site.rs` 全文 447 行读完，`submit` / `poll` / `cancel` / `download_start` / `HAS_PROMPT` / `DOWNLOAD_READ` / `CLOSE_LIGHTBOX` 全部是同步 IIFE 返回普通对象，无 `async`/`await`/Promise（单测也有断言）；`download` 仍是「stash 到 `window.__musedeskVideoDl` + Rust 轮询 `DOWNLOAD_READ_SCRIPT`」。我把 9 段脚本从 Rust 模板原样展开（模拟 `format!` 的 `{{`/`}}`）后逐个 `node --check`：全部语法 OK；展开出的 `poll_script(Some(...))` 与真站探针留档 `verify-shell/m4_script_poll_rid.js` **逐字相同**。
- **Rust `format!` 转义**：`submit_script` / `poll_script` / `cancel_script` / `download_start_script` 里所有字面花括号都写成 `{{`/`}}`（`{{ error: … }}`、`{{ status: … }}`、`new Event("input", {{ bubbles: true }})`、`(function(){{ … }})()`），占位符 `{ver}` / `{rid}` / `{text}` / `{u}` 全部有传参（`ver = SITE_SCRIPT_VERSION`、`rid` = `js(id)` 或 `"null"`、`text = js(&format!("{VIDEO_PROMPT_PREFIX}{}", prompt.trim()))`、`u = js(url)`）；`CLOSE_LIGHTBOX_SCRIPT` / `HAS_PROMPT_SCRIPT` / `DOWNLOAD_READ_SCRIPT` 是普通 `&str`（不走 `format!`），单花括号合法。
- **JS 正则转义**：模板是 `r#"…"#` 原始串，`\s` 原样进入 JS（展开结果 `/(can't|cannot|unable to|failed to|not able to)\s+(create|generate|make)/i`、`last.replace(/\s+/g, " ")` 正确）；uuid 正则刻意用 `[0-9a-f]{{8}}-…` 而不是 `\d`，展开后是 `/([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})/`，无转义歧义。
- **`task_from` width/height**：`video_site.rs:256-258` 用 `Value::as_u64` 读 `width`/`height`（JS 侧 `lv.videoWidth || 0` 是整数，JSON 输出 `1280` 走 `as_u64` 成立）；单测断言 `(1280, 720)`；`executor.rs:2937-2947` 的 `absorb_video` 只在 `snap.width > 0` / `snap.height > 0` 时覆盖，不会用 0 抹掉已有值；`VideoTask.width/height` 在 runtime 里没有逻辑消费方（只有 `video.rs` 的 config `height` 校验），属纯元数据。
- **`chat_url_of`**：`video_site.rs:271-281` 取 `scheme://host` 后拼 `CHAT_PATH = "/"`（`host` 含端口，`after.find('/')` 缺省为整串）；单测覆盖 `https://muse.ai/chat/abc?x=1` → `https://muse.ai/`、`http://127.0.0.1:7777` → `http://127.0.0.1:7777/`、`not a url` → `None`。
- **`ensure_video_page` / `has_composer`**：`video_site.rs:283-317`，`has_composer` 用 `matches!(eval_value(win, HAS_PROMPT_SCRIPT, 2_000).await, Ok(Value::Bool(true)))`（合法模式，只有 `Ok(true)` 算命中，`Err`/非 bool 一律 false）；composer 在就立刻返回（保住 `window.__musedeskVideoBase` 与在跑的任务），不在才 `navigate(chat_url_of(base_url))` → 睡 800 ms → 400 ms 轮询到 `VIDEO_PAGE_TIMEOUT_MS = 20 s`，超时文案带 `(script v2)`。
- **`bot_cmds.rs` 两处调用**：`:1081` / `:1090` 由 `remote_id.as_deref().unwrap_or("")` 改为 `remote_id.as_deref()`（`poll_script`/`cancel_script` 签名同步改成 `Option<&str>`，空串/纯空白在 Rust 侧归一到 `null`）。
- **锁与死锁**：`video_eval`（`bot_cmds.rs:1106-1136`）在 `:1123-1126` 取 `account_turn_lock(account_id)` 并在函数返回时释放；`video_download`（`:1140-1165`）**自身不持锁**，顺序调用 `video_eval`（start → 每 400 ms read → 成功后再一次 `CLOSE_LIGHTBOX_SCRIPT`），不存在重入；`WebviewRunner::video`（`:1069-1101`）不持锁；`WebviewRunner::run`（`:1059-1063`）持锁但 `run_prompt_in_webview`（`:764`）全文不调 `video_eval`/`account_turn_lock`（grep 命中只有 1034 / 1059 / 1123 + 两条测试）。**无死锁**。
- **关灯箱时机**：`bot_cmds.rs:1158` 在 `v.done == true` 且 `b64_decode` 成功、字节非空之后才 `let _ = video_eval(…, CLOSE_LIGHTBOX_SCRIPT, 10_000)` —— 字节已在 Rust 内存里，`blob:` 即使随灯箱卸载被回收也不影响产物；错误路径（fetch 报错 / 120 s 超时）不关灯箱（见发现 1）。
- **`cargo test --offline`（在 `rust/` 下跑，仓库根没有 `Cargo.toml`）**：`EXIT=0`，计数 `0 / 35 / 24 / 6 / 23 / 13 / 4 / 26 / 13 / 32 / 15 / 13`（desktop **24**，`video_site::tests` **7/7**：`submit_script_uses_the_chat_composer_and_the_site_prefix`、`poll_script_reads_the_bubble_then_the_lightbox_player`、`cancel_script_clicks_the_composer_stop_button`、`download_script_stashes_the_bytes_on_window`、`task_from_maps_each_error_class`、`task_from_reads_the_live_snapshot`、`chat_url_of_keeps_scheme_and_host_only`），与文档期望逐项一致；留档 `verify-shell/rev56_cargo_test.out`。
- **`node rust/scripts/ui_smoke.mjs`**：`331 passed, 0 failed, 331 total`，`EXIT=0`；留档 `verify-shell/rev56_smoke.out`。
- **对照实验独立复跑**：先记跑前 `git diff | sha256sum` = `60d8dcb6…bc46f` 与 5 个文件 sha（`video_site.rs b551053a…`、`bot_cmds.rs f00ead7f…`、`DESIGN-video.md 99e165b4…`、`VERIFICATION.md c652109d…`、`README.md 71fa2184…`）。`python p836_cf_rev56.py backup` → `backup 21587 bytes b551053a8694a072`；G1 = `6 passed; 1 failed`（`submit_script_uses_the_chat_composer_and_the_site_prefix`）、G2 = `6 passed; 1 failed`（`task_from_reads_the_live_snapshot`，`left: (0, 0) right: (1280, 720)`）、G3 = `6 passed; 1 failed`（`cancel_script_clicks_the_composer_stop_button`），每组 `restored identical: True`，均 `rc 101`。跑后 `git diff | sha256sum` 仍为 `60d8dcb6…bc46f`，5 个文件 sha 与跑前逐个相同（`git diff --stat` 仍 +303/−133）。跑完已把 `.bak` 还原成评审前的 21,586 B（见发现 5）。
- **留档存在与大小**（`ls -la verify-shell/`）：`p836m4_start4.out` 8,628 B、`m4_tasks_done.json` 830 B、`m4_events_done.jsonl` 2,545 B、`m4_video_vt-d749bc43.mp4` **12,793,914 B**、`p836_cf_G1/G2/G3.out` 3,139 / 1,691 / 1,787 B、`p836_cf_rev56.py` 3,234 B、`video_site.rs.p836r56.bak` 21,586 B、`m4_tasks_v1_sitechanged.json` 750 B、`m4_events_v1_sitechanged.jsonl` 1,189 B、`m4_chat_send.mjs` / `m4_chat_send.log`、`m4_createvideo.json`、`m4_composer2.json`、`m4_open_media.json`、`m4_probe_scripts.out`、`m4_act.mjs` / `m4_tmp.mjs`、`p836m4_accounts.backup.json` 全部存在。
- **产物校验**：`m4_video_vt-d749bc43.mp4` 逐 box 走过 = `ftyp 32 (major isom, compat isom/iso2/avc1/mp41)` + `uuid 18,976` + `moov 8,356` + `free 8` + `mdat 12,765,933` + `uuid 609`，合计 **12,793,914 B** 与文档一致（`moov 8356` / `mdat 12,765,933` 准确）。
- **真站留档自洽**：`m4_events_done.jsonl` 14 条事件顺序 = `node.dispatched → submitted (5s, 9:16) → processing 20% → 40% → 20% → 60% → node.artifact …video-vt-d749bc43-1.mp4 → completed: video-vt-d749bc43-1.mp4 → node.completed → project.completed`，与 VERIFICATION 第四十轮逐字一致；`m4_tasks_done.json` `remoteId 0287bfa1-6e87-4b85-8fd8-aa9dd35b9d34`、`url blob:https://muse.ai/11d37539-51ff-4f24-8a13-c1d56f19aafa`、`width 1280 / height 720`、`status completed`、`file video-vt-d749bc43-1.mp4`；`p836m4_start4.out` 01:35:26 起 → 01:37:22 `state=done m4done=true … final state=done waited=116s`（**116 s** ✓）、`project proj-1a2963d42a2-0` ✓；v1 失败留档 `m4_tasks_v1_sitechanged.json` 项目 `proj-1a2962b15a3-0`、`error: site_changed: generate button not found (script v1)` 与 `m4_events_v1_sitechanged.jsonl` 的 `video_generate video: site_changed: generate button not found (script v1)` 一致 ✓。
- **真站 DOM 依据**：`m4_createvideo.json` 点了「创建视频」后 `href = https://muse.ai/`、`textareas[0] = {ph:"消息", aria:"消息"}`；`m4_composer2.json` 该 textarea 的 `dh = data-hatch-composer-prehydration-input=true`、`txt = "I want to create a video of"`（无尾空格，正好与 `VIDEO_PROMPT_PREFIX` 的尾空格拼上）；`m4_open_media.json` 气泡 `aria-label="打开动画视频media-generation-…-833ada67-4013-4ea2-b038-7e2dd1b2d274.mp4"`、`data-hatch-video-wrapper="true"`、内部只有 poster `<img>`，灯箱 `dialogs` 文本带同一文件名、里面 `<video>` 是 `blob:`、1280×720、dur 10。
- **`m4_probe_scripts.out` 实测**（生成的 v2 脚本在真站页面上直接 eval）：`poll_none => {status:"processing", progress:60, remoteId:"0287bfa1-…"}`、`poll_rid#1 => {… completed … width:0, height:0}`、`poll_rid#2 => {… completed … width:1280, height:720}`、`poll_miss => {status:"processing", progress:40}`、`close_lightbox => {closed:true, via:"button"}`、`after => {lb:false, base:1}`。
- **假 DOM 边界实测**（node + 假 `document`/`window` 跑展开后的脚本，10 例）：无基线无 rid → `processing 10`；新气泡 → `processing 60 + remoteId(uuid)`；灯箱标题匹配 → `completed 1280×720`；**灯箱标题不匹配 → 永远 `processing 60`**；`videoWidth=0` → **`completed 0×0`**；rid 已存、气泡消失、`__musedeskVideoLastBody` 未设且最后一条助手消息是旧失败文案 → **直接 `failed`（带旧文本）**；`__musedeskVideoBase` 被写成字符串 → `processing 40`（不抛异常）；`stop` 在且无气泡 → `processing 20`；灯箱在但 `<video>` 还没挂 → `processing 60`；无灯箱 → `pick.click()` 恰好点一次（`pick` 为 null 时提前 return，不会空引用抛异常）。
- **换行**：`VERIFICATION.md` 2330/2330 CRLF、`rust/README.md` 1859/1859 CRLF（无孤立 LF/CR）；`DESIGN-video.md` 397 行全 LF、`video_site.rs` 447 行全 LF、`bot_cmds.rs` 1917 行全 LF，与要求一致。
- **文档数字**：`VERIFICATION.md` 第四十轮计数（0/35/24/6/23/13/4/26/13/32/15/13、desktop 23→24、`video_site::tests` 6→7、新增 `cancel_script_…` + 四条按 v2 改写）与实测一致（实际改写的是 submit / poll / task_from_reads_the_live_snapshot / chat_url_of 四条，download 那条只加了 `CLOSE_LIGHTBOX_SCRIPT` 断言）；`rust/README.md` Fortieth pass 段（v2 流程、116 s、remoteId、1280×720、12,793,914 B、23→24、smoke 331、G1–G3 1/1/1）与事实一致；`DESIGN-video.md` §12 表格（页面 / submit / poll / cancel / download / `task_from` 六行）与代码逐条对得上（`[data-hatch-media-lightbox]` 的 `h2`/标题不匹配不采信、基线丢失重置、`progress 10/20/40/60` 全对）。

### 发现表

| 编号 | 级别 | 文件:行 | 问题 | 处置 |
| --- | --- | --- | --- | --- |
| 1 | 中 | `video_site.rs:143-154` | 灯箱已开但标题不含本任务 id 时（上一次任务超时/取消/下载失败遗留的模态，或轮询期间用户点了别的视频），`if (!lb) pick.click()` 不执行、也不关灯箱 → 永远 `processing 60`，卡到 `timeoutSec`（默认 600 s）；且 `video_timeout` / `fail_video` / 下载失败路径都不关灯箱，一次超时会把该账号后续视频任务都带进这个状态（假 DOM 用例 4 复现） | 不阻断本轮；建议下一轮：poll 在 `lb && (!lv || 标题不匹配)` 时先关灯箱再 `pick.click()`，并让 `video_timeout` / 失败路径也调 `CLOSE_LIGHTBOX_SCRIPT` |
| 2 | 低 | `video_site.rs:150` | `completed` 不要求 `videoWidth > 0`：灯箱刚挂载时 `<video>` 元数据未加载会返回 `width:0,height:0`（真站探针 `poll_rid#1` 就是这个结果，2.5 s 后 `#2` 才是 1280×720）；`pollMs` 允许低到 1 ms，任务行会静默记 0×0（`absorb_video` 只保留非 0，先拿到 0 就一直是 0） | 记 NOTE；建议 `if (lv.videoWidth > 0)` 才判 completed |
| 3 | 低 | `video_site.rs:133-138` | submit 之后整页刷新时 `__musedeskVideoLastBody` 丢失 → `seen = ""`，若线程最后一条助手消息恰好是旧失败文案（`can't create…` / `无法生成…`），poll 会直接判 `failed` 并带上那条旧文本（假 DOM 用例 6 复现） | 记 NOTE；建议改成 `if (seen && last !== seen && …)` |
| 4 | 低 | `video_site.rs:51 / :65 / :293` | `HAS_PROMPT_SCRIPT` 与 submit 都退化到「任意 `textarea`」，`ensure_video_page` 也不再校验路由。真站现状安全（`m4_feed.json` / `m4_lib.json` 均 `textareas: 0`，只有聊天页有）；若别的路由将来出现 textarea，会把 prompt 打进错误的框并报不可重试的 `siteChanged` | 记 NOTE；建议 submit 只用 `textarea[data-hatch-composer-prehydration-input]` |
| 5 | 低 | `video_site.rs:447` | 文件末尾多一个空行：工作区 21,587 B ≠ `.bak` 21,586 B（`.bak` 09:38 打的，文件 09:43:56 又改过）。文档的 21,586 B 对 `.bak` 成立，但按现状跑 `p836_cf_rev56.py G*`（不先 `backup`）恢复后工作区会少这一行、`git diff` sha 会变 | 建议删掉末尾空行（回到 21,586 B）或重跑 `backup` 并把文档数字改 21,587 |
| 6 | 低 | `VERIFICATION.md` 第四十轮 | 时间线「t=78 s 气泡出现」无直接留档：`m4_chat_send.log` 只数 `<video>`（气泡只有 poster），78 s 时 `vids=1`、`stops=2`，81 s 才出现 `Here's your cat … 视频时长：0:10` | 建议改成「t=78 s 重新进入生成态，t=81 s 回复与视频落地」或标注为推断 |

### NOTE（不阻塞）

- `video_download` 关灯箱走的是 `video_eval`，会先跑 `ensure_video_page`（`HAS_PROMPT_SCRIPT`）；若灯箱开着时 composer 的 textarea 不在 DOM，会跳回 `https://muse.ai/` 整页重载（字节已在 Rust 手里，不影响产物，但会清掉线程与 `__musedeskVideoBase`）。真站探针 `after => {lb:false, base:1}` 说明本次没发生；更稳的写法是直接 `eval_value(&win, CLOSE_LIGHTBOX_SCRIPT, 10_000)`。
- 下载失败（fetch 报错 / 120 s 超时）不关灯箱，与发现 1 同源。
- `cancel_script` 找不到 stop 按钮时也回 `{status:"cancelled"}`（与 v1 行为一致，executor 丢弃该回复），无副作用；真站 `stops=2` 是外层 `[data-hatch-composer-action="stop"]` + 内层 `[data-testid="hatch-composer-stop-button"]`，submit 的 busy 判定用外层、cancel 的 `[data-hatch-composer-action="stop"] button` 命中内层，两者都成立。
- `poll_script` 的 `pick.click()` 在 `pick == null` 时提前 return，不会空引用抛异常；`base.indexOf` 在 `__musedeskVideoBase` 不是数组时也不抛（假 DOM 用例 7）。
- `submit_script` 在 dispatch `input` 后同步读 `btn.disabled`：真站 React 离散事件同步 flush，M4 实跑通过；若某次读到 disabled 会返回可重试的 `busy`，不影响正确性。
- 评审复跑把 `p836_cf_G1..G3.out` 覆盖为本次输出（同为 6/1 红，内容等价，仅编译耗时数字不同），并按指示先跑了 `backup`；跑完已把 `.bak` 还原成 21,586 B，工作区 5 文件 sha 与跑前逐个一致。
- `cargo test` 必须在 `rust/` 下跑（仓库根无 `Cargo.toml`），文档里写的是 `cargo test --offline`，属既有约定。

### 必须修改项（若有）

无阻断项。发现表 5（末尾空行，1 行删掉即可）建议本轮顺手处理；发现表 1（中，灯箱残留会把后续任务卡到 `timeoutSec`）建议下一轮修。

### 结论

**PASS WITH NOTES** — 高 0 项、中 1 项、低 5 项。v2 脚本与真站留档完全对得上（生成脚本与 `m4_script_poll_rid.js` 逐字相同、产物 12,793,914 B 逐 box 走过、事件/任务行/探针输出自洽），全量 Rust 测试（0/35/24/6/23/13/4/26/13/32/15/13）与 smoke（331/0）独立复跑全绿，三组对照独立复现 6/1 红且工作区前后 sha 一致，换行与文档数字均核对无误；剩下的是一条灯箱状态清理的健壮性缺口和四条低级别边界/文档细节。

### 审议后修复（rev56）

- 发现 1（中，灯箱归属）：`poll_script` 加 `var mine = !!lb && (!id || title.indexOf(id) >= 0)`；非 mine 灯箱先点 `button[aria-label="关闭"]`（否则 `Escape`）再返回 `processing 55`；mine 但无 `<video>` → `processing 65`；`cancel_script` 也先关残留灯箱。
- 发现 2（低，0×0 播放器）：`completed` 要求 `lv.videoWidth > 0 && lv.videoHeight > 0`，否则 `processing 80`。
- 发现 3（低，旧失败文案）：条件改为 `if (seen && last && last !== seen && …)`。
- 发现 4（低，任意 textarea 回退）：`submit_script` 只认 `textarea[data-hatch-composer-prehydration-input]`；`HAS_PROMPT_SCRIPT` 的回退保留（未改，NOTE）。
- 发现 5（低，末尾空行）：删掉；`video_site.rs` 现 24,991 B / 506 行，`.bak` 重新 `backup`（24,991 B，sha256 `d5c2819a9ee2ace5…`）。
- 发现 6（低，时间线措辞）：`VERIFICATION.md` 改为「t=78 s `stop` 又出现（仍在生成）→ t=81 s 文本回复 + `视频时长：0:10`（气泡 `sr-only` 时长，`data-hatch-video-ready="false"`，只有 poster）→ t=151 s 点开灯箱才读到 1280×720 的 `<video>`」，按 `m4_chat_send.log` 逐行核对。
- 测试：新增 `rev56_guards_stale_lightbox_zero_size_and_old_failure_line`，submit / poll / cancel 三条补守卫断言；`cargo test --offline` 全绿 `0 / 35 / 25 / 6 / 23 / 13 / 4 / 26 / 13 / 32 / 15 / 13`（desktop 25，`video_site::tests` 8）；`ui_smoke.mjs` 331 passed / 0 failed。
- 对照实验重跑（`p836_cf_rev56.py`，新增 G4 = poll 的 `videoWidth > 0` 守卫换 `if (true)`）：G1 7/1、G2 7/1、G3 6/2、G4 6/2，每组 `restored identical: True`，跑前/跑后 `git diff -- video_site.rs | sha256sum` 均为 `c28bd4f7265263b3…f358b8`；留档 `p836_cf_G1..G4.out`。
- 未修（NOTE，留档）：`video_timeout` / 失败路径不关灯箱；`video_download` 的 `CLOSE_LIGHTBOX_SCRIPT` 走 `video_eval`（先过 `ensure_video_page`）；`HAS_PROMPT_SCRIPT` 仍回退任意 `textarea`；`cancel_script` 找不到 stop 也回 `cancelled`。

## rev57：P8.37（`ensure_account_window` 0x80080005 排查）审议

独立审议者：general-purpose sub-agent（只读，未改仓库文件；评审期未启动 `MuseDesk.exe`、未访问 muse.ai，只在 `verify-shell/` 外置目录与 `C:/Users/sfkj/AppData/Local/Temp/` 做留档核对，并跑了纯查询脚本 `jobself.py`）。审议对象：工作区未提交 diff（2 文件，+60/−10，branch main），文件：`VERIFICATION.md`（+44/−1）、`rust/README.md`（+16/−9）。本轮为纯文档轮，无代码改动。

### 核查事实

- **改动面**：`git --no-pager diff --stat` = `VERIFICATION.md | 45 +++++…` / `rust/README.md | 25 +++…`，`2 files changed, 60 insertions(+), 10 deletions(-)`；`--numstat` = `44 1 VERIFICATION.md`、`16 9 rust/README.md`。`git status --porcelain=v1` 只有两条 ` M`（无新增/未跟踪文件），分支 `main`，HEAD `94e9b09 P8.36 rev56`。全文 diff 3 个 hunk（VERIFICATION 1 个、README 2 个），无无关行、无空白噪声（`git diff --check` 只报 1 条 EOF 空行，见发现 1）。
- **换行/编码**：`core.autocrlf=true`、仓库无 `.gitattributes`（git blob 存 LF，工作区检出 CRLF，因此 diff 干净）。python `newline=''` 统计：`VERIFICATION.md` 421,734 B / 2383 行 2383 CRLF / 孤立 LF 0 / 孤立 CR 0；`rust/README.md` 167,213 B / 1874 行 1874 CRLF / 0 / 0。两个文件都仍是全 CRLF。**末尾**：README 结尾 `。\r\n`（无多余空行）；VERIFICATION 结尾 `。\r\n\r\n`——比 HEAD 多一个空行（`git diff --check` → `VERIFICATION.md:2383: new blank line at EOF.`）。
- **文档结构/层级**：新增段 `VERIFICATION.md:2342` = `### 第四十一轮（P8.37）：…`，与上一轮 `:2282` `### 第四十轮（P8.36 rev56）：…` 同为三级；本轮专属 `## 对照实验` 在 `:2375`、`### 未验证 / 已知缺口（P8.37 后）` 在 `:2379`，位置与 rev56（`:2324` / `:2332`）完全同构。全文件 `## 对照实验` 共 26 处（第三十二轮起每轮各一，另有「真壳端到端验证」大段内的多条子实验）；40 个 `### 第N轮` 标题里 30 个（第二轮–第三十一轮）没有独立 `## 对照实验`，属历史写法；本轮相对 HEAD 只**新增 1 个** `## 对照实验` 标题，无重复、无错层。
- **脚本存在与体量**（`verify-shell/`，13 个全在）：`launch_env.py` 2,357 B/73 行、`jobself.py` 2,278 B/29 行、`wct.py` 3,223 B/80 行、`wct2.py` 2,548 B/39 行、`trial.ps1` 3,988 B/79 行、`trial2.ps1` 1,556 B/25 行、`hb.mjs` 941 B/20 行、`gs.mjs` 565 B/8 行、`act_long.mjs` 581 B/11 行、`env_ps.txt` 37,154 B/**230 行**、`env_bash.txt` 38,720 B/**245 行**、`tokeninfo.py` 1,350 B/34 行。文档的「`env | sort` 245 行 / `Get-ChildItem env:` 230 行」与 `wc -l` 逐个对上。
- **`jobself.py` 源码与默认输出**：源码第 13 行 `k32.QueryInformationJobObject(None, 9, ctypes.byref(ext), …)`（`None` = 自身 job，class 9 = `JobObjectExtendedLimitInformation`），随后 `class 4` 查 `JobObjectBasicUIRestrictions` —— 与文档「查自身 job」一致。本机实跑输出：`QueryInformationJobObject(NULL) ok True err 0` / `LimitFlags=0x2000 KILL_ON_JOB_CLOSE` / `ActiveProcessLimit=0 ProcessMemoryLimit=0 JobMemoryLimit=0` / `UI ok True err 0 mask=0x0` —— 与文档的 `0x2000 KILL_ON_JOB_CLOSE`、`ActiveProcessLimit=0`、`UIRestrictions=0x0` 逐项一致。但脚本**不打印 `IsProcessInJob`**（见发现 3）。
- **`tsbx.dll` 路径**：`ls -la` 命中 `D:/Program Files/WorkBuddyAI/versions/5.13.2/resources/app.asar.unpacked/cli/vendor/sandbox/5.13.15/tsbx.dll`，**1,419,032 B**，mtime 2026-12-17 21:01 —— 路径与文档逐字相同。
- **WebView2 目录**：`C:\Program Files (x86)\Microsoft\EdgeWebView\Application` = `154.0.4258.48`（10-02 01:39）、`154.0.4258.53`（10-04 03:44）、`154.0.4258.62`（10-07 21:44）+ `SetupMetrics` —— 确实只有这三个版本目录，`.62` 目录时间 2026-10-07 与文档一致。
- **临时日志仍在**（未清理）：`C:/Users/sfkj/AppData/Local/Temp/` 下 `wv2_ps2.txt` 147,478 B(807 行, 10:37)、`wv2_ps3.txt` 59,333 B(368 行, 10:37)、`wv2_ps4.txt` 64,244 B(406 行, 10:38)、`wv2log.txt` 155,848 B(864 行, 10:21)、`md_out.txt` 0 B(10:57)。
- **日志数字核对**：`grep -c "acct-1a28888b60a-1"` → `wv2log.txt` 14、`wv2_ps3.txt` 14、`wv2_ps4.txt` 14（与文档「14 行日志」对上）；`wv2_ps2.txt` 里 `60a-1` 为 **0** 行、但有 14 行 `acct-1a28888b5ad-0`（启动账号的 UDF）。时间间隔：日志首行到 UDF 行为 0.95 s（wv2log 10:19:08.233→10:19:09.184）、0.94 s（ps3）、0.92 s（ps4），「1.6 s」只能在「从进程 spawn 起算」时成立（无留档）。
- **A/B 与试次数字**：表格（`:2350` 282 ms / `:2351` 57 ms）与 `## 对照实验`（`:2377`）逐字一致；`13/13 = trial.ps1 5 组（CFG1–CFG5，已读源码确认 5 个配置各 1 次 activate）+ trial2.ps1 8 次循环（`for $n=1..8`，8 次 activate）= 5+8` ✓；`8 次失败 = 6 次卡死 + 2 次 53/57 ms` ✓；文档的启动方式枚举（`Start-Process` + python `Popen` DEVNULL / 继承 stdio / `CREATE_NEW_CONSOLE` / `DETACHED_PROCESS`）与 `trial.ps1` CFG1–CFG5 逐条对得上。
- **留档缺口**：`verify-shell/` 里**没有** `trial.ps1` / `trial2.ps1` / `hb.mjs` / `gs.mjs` / `act_long.mjs` 的任何运行输出（`grep -rl "CFG1\|T1 port=\|startupAcct"` 只命中 `trial.ps1` 自身和生成脚本 `edit_verif_rev57.py`；`ls` 2026-12-21 10:20–11:05 只有脚本 `launch_env.py`/`jobself.py`/`tokeninfo.py`/`wct*.py`/`trial*.ps1`/`hb.mjs`/`gs.mjs`/`act_long.mjs`/`js.mjs` 和编辑脚本）。282 ms / 57 ms / 53 ms / 13/13 / 561–995 ms / 端口 56535 这几组数字目前只能回溯到本次会话记录，磁盘上无 `.out`/`.log`（见发现 4）。旧证据仍在：`p836m4_start2.out` / `p836m4_poll1.out` 逐行含 `HRESULT(0x80080005) … "服务器运行失败"`，支持 rev56 那条挂起项的原始现象描述。
- **环境变量 diff 实算**（python 按 `key=value` 解析两份留档）：`env_ps.txt` 228 个键（另有 2 行非 kv 的 `X-Client-Platform: windows` / `X-Client-Product: WorkBuddy`），`env_bash.txt` 240 个键（另有 3 行 `}` 来自 `BASH_FUNC_*%%` 多行函数体）。不同的公共键实为 12 个：`BAGGAGE`、`BASH_ENV`、`CODEBUDDY_CONVERSATION_MESSAGE_ID`、`CODEBUDDY_SAFE_DELETE_REPORT_PATH`、`CODEBUDDY_TOOL_CALL_ID`、`LSBOX_AUDIT_SHMEM`、`LSBOX_SHMEM_NAME`、`PATH`、`PATHEXT`、`PSMODULEPATH`、`SANDBOX_IPC_TRACE_PARENT`、`TRACEPARENT`；只在 PS 侧的 2 个：`WECOM_CLI_ACCESS_TOKEN`、`WECOM_CLI_ADDITIONAL_HEADERS_ENTERPRISE_ID`；只在 bash 侧的 13 个：`BASH_FUNC_rm%%`/`rmdir%%`/`unlink%%`、`CODEBUDDY_ARTIFACTS`、`CODEBUDDY_CURRENT_MODEL_ID`、`CODEBUDDY_SERVICE_PROXY_URL`、`EXEPATH`、`HOME`、`MSYSTEM`、`OLDPWD`、`PWD`、`SHLVL`、`_`。所有 `WORKBUDDY_*`（36 个）与 `CHROME_CRASHPAD_PIPE_NAME` 两侧完全同值（`SANDBOX_CENTER_IPC_ADDRESS` / `SANDBOX_CENTER_UID` / `SANDBOX_IPC_TRACE_SESSION` / `SANDBOX_SESSION_VFS_ENABLED` / `SANDBOX_VFS_WORKER_NODE` 同值，`SANDBOX_IPC_TRACE_PARENT` 不同）。`LSBOX_SHMEM_NAME` 例：`Local\LiteSandbox_14568_03527de4-…-_9xx20SFfUtdO9ueP` vs `…_Tqy10SFfUtdO9ueP`，`LSBOX_AUDIT_SHMEM`：`Local\LiteSandbox_Audit_14568_322933218` vs `…322960468` —— 「每调用一个随机后缀/递增」成立，与 `tsbx.dll` 同属 LiteSandbox 命名空间。
- **`tokeninfo.py`**：读源码确认查 `TokenElevation`(20) 与 `TokenIntegrityLevel`(25) 并 `ConvertSidToStringSidW`，输出 `elevated N` + `integrity sid S-1-16-…`，与文档「medium（`S-1-16-8192`）、`elevated 0`」口径一致（本轮未对运行进程复跑）。
- **`rust/README.md` 与 VERIFICATION 互照**：Launch note（`:1549-1559`）与「Shell environment (resolved in P8.37…)」（`:1866-1870`）方向一致（都是「调用保活 + 无重试，因为 57 ms 确定性」），与 VERIFICATION `:2371`「不加 `ensure_account_window` 重试（失败是确定性的 57 ms，重试只会把 57 ms 变成 3×57 ms）」不矛盾；唯一数字不一致见发现 5。
- **「会话结束 vs Bash/PowerShell 工具」措辞**：新增段与 README 都明确写成「调用有没有结束」，并把「Bash 行 PowerShell 不行」显式标为假象（`:2364`、README `:1556-1557`），未发现把变量错记成 shell 类型的残留表述。`未验证` 段（`:2382`）明确「只做了黑盒归因…没有反编译」，与根因段（`:2367`）的语气落差见发现 6。
- **过度断言检查**：`tsbx.dll` 存在性、`LSBOX_*` 每调用不同、A/B 时序都有据；但「绑在会话对象上→会话对象消失→COM 起不来」的因果链、「手点启动的真壳没有沙箱注入，不受影响」、「启动时建窗口发生在发起调用还没结束的那 1–2 s 内」是推断，未反编译也未实测手点启动（发现 6）。没有任何把没测过的写成测过的硬伤（如 UI 冒烟、`cargo test` 本轮确实没跑也没声称跑了）。

### 发现表

| 编号 | 级别 | 文件:行 | 问题 | 处置 |
| --- | --- | --- | --- | --- |
| 1 | 低 | `VERIFICATION.md:2383` | 文件末尾多一个空行：HEAD 是 `。\r\n`，现为 `。\r\n\r\n`，`git diff --check` → `VERIFICATION.md:2383: new blank line at EOF.`（与 rev56 发现 5 同类） | 删掉末尾那一个空行即可（1 行） |
| 2 | 中 | `VERIFICATION.md:2350-2351`、`:2353-2354`、`:2377` | 本轮全部核心测量（282 ms / 57 ms / 53 ms / 13/13 / 8 次失败 / 6 次卡死 / 561–995 ms / 端口 56535）在 `verify-shell/` **无任何运行留档**，只有脚本；同轮 rev56 的惯例是 `.out` 落盘（`p836m4_start*.out`、`rev56_cargo_test.out`）。结论目前只能回溯到会话记录，离线不可复核 | 不阻塞（结论自身自洽、脚本可复跑）；建议补 `rev57_trial1.out` / `rev57_trial2.out` / `rev57_ab.out` 三份留档并在 `:2350` / `:2377` 引用 |
| 3 | 低 | `VERIFICATION.md:2359`、`:2373` | `IsProcessInJob=True` 不是 `jobself.py` 的输出（该脚本只打 `LimitFlags` / `ActiveProcessLimit` / `ProcessMemoryLimit` / `UIRestrictions`），它出自 `verify-shell/jobinfo.py`（按 pid 外部查，入口就是 `IsProcessInJob` + `OpenProcess`）；脚本清单 `:2373` 也没列 `jobinfo.py` / `js.mjs` / `m4r57_p2.mjs` | 把 `IsProcessInJob=True` 归到 `jobinfo.py`，清单补三名 |
| 4 | 低 | `VERIFICATION.md:2361` | 环境变量 diff 描述与实测不符：称「`SANDBOX_*` 两侧同值」，实际 `SANDBOX_IPC_TRACE_PARENT` 一侧 `ts-msg-1849`、另一侧 `ts-msg-1854`；「只有 … 不同」还漏列 `BASH_ENV`（`safe-delete-bash-env.sh` vs `shell-runtime-bash-env.sh`）、`CODEBUDDY_CONVERSATION_MESSAGE_ID`、`CODEBUDDY_SAFE_DELETE_REPORT_PATH`，以及只在 PS 侧的 `WECOM_CLI_ACCESS_TOKEN` / `WECOM_CLI_ADDITIONAL_HEADERS_ENTERPRISE_ID` | 改成「除 `SANDBOX_IPC_TRACE_PARENT`（每调用递增）外 `SANDBOX_*` / `WORKBUDDY_*` 同值」，并补列漏项；结论（这些差异都不是变量）不受影响 |
| 5 | 低 | `rust/README.md:1555` vs `VERIFICATION.md:2353` | README 写「While the call is alive, 13/13 activations succeed (282-995ms)」，把 `hb.mjs` A/B 的那一次 282 ms 混进 13 次激活区间；VERIFICATION 的口径是 13/13 = **561–995 ms**，282 ms 是另一条（同进程 A/B 的 t+70 s 样本） | README 改 `561-995ms`（或写 `13/13 (561-995ms), plus the 282ms A/B sample`） |
| 6 | 低 | `VERIFICATION.md:2367`、`:2371`、`:2355`、`rust/README.md:1551`、`:1867` | 过度断言/推断写成事实：根因段断言 `tsbx.dll`「绑在每次工具调用的会话对象上…会话对象消失→浏览器进程起不来」，实际只有黑盒证据（模块列表 + `LSBOX_*` 每调用不同 + A/B 时序），缺口段 `:2382` 已注明未反编译，两处语气不一致；「手点启动的真壳没有沙箱注入，不受影响」与「启动时建窗口发生在发起调用还没结束的那 1–2 s 内」（1–2 s 无留档）同样未实测 | 根因段加「（黑盒归因）」限定；「手点启动」与「1–2 s」标注为推断或补一次实测 |
| 7 | 低 | `VERIFICATION.md:2363` | 日志数字/措辞两处偏松：（a）「1.6 s 起来」按日志首行到 UDF 行只隔 0.92–0.95 s（1.6 s 须从进程 spawn 起算，无留档）；（b）「一行账号 UDF 的日志都没有」不精确——`wv2_ps2.txt` 里有 14 行启动账号 `acct-1a28888b5ad-0` 的 UDF 日志，只是目标账号 `60a-1` 为 0 行 | 改成「没有目标账号 UDF 的日志」；1.6 s 改成「约 0.9 s（自日志首行）」或注明起算点 |
| 8 | 低 | `VERIFICATION.md:2381` | 「rev55 / rev56 的 4+5 条 NOTE」与本文上一节口径不一致：上一节写的是「rev55 的两条 NOTE」+「rev56 NOTE（4 项）」，`REVIEW.md` rev55 NOTE 段是 4 条、rev56 是「中 1 / 低 5」 | 统一说法（例如「rev55 的 4 条 NOTE + rev56 的 5 条低级别（其中 4 条已记为 NOTE）」） |

### NOTE（不阻塞）

- `wct.py` / `wct2.py` 列进了脚本清单（`:2373`），但正文没有引用等待链（Wait Chain Traversal）的结果——那正是「主线程卡在 COM 激活」最直接的一手证据（`wct.py` 里 `OBJTYPE[9] = "ComActivation"`）。建议补一句结论或把 `python wct.py <pid>` 的输出落盘。
- `env_ps.txt` / `env_bash.txt` 的「230 / 245 行」是 `wc -l` 口径（含 2 行 `X-Client-*` / 3 行 `}`），逐项 diff 需先按 `key=value` 解析；另外这两份留档里有明文凭据（`WORKBUDDY_VLM_AUTH_TOKEN`、`WORKBUDDY_PAC_RPC_TOKEN`、`WECOM_CLI_ACCESS_TOKEN`、`CODEBUDDY_DOCUMENT_TOKEN`、`MUSE2API_KEY` 等），在仓库外、未进 git，评审里不复述值，提醒别把它们贴进 `REVIEW.md` / commit。
- 临时日志都还在（`wv2_ps2/3/4.txt`、`wv2log.txt`、`md_out.txt`，10:21–10:57），未清理；文档 `:2363` 只写了 `--log-file=…`，可补上实际文件名便于复核。
- `6 次主线程卡死（activate_account 30–240 s 不返回…）` 的时长口径来自 `act_long.mjs` 的 `timeoutMs` 参数（trial 里 15000/20000/240000）与 `hb.mjs` 的 120000，脚本本身能说明，但同样无输出留档。
- 本轮确实没有重启 `MuseDesk.exe`：`tsbx.dll` 在 `MuseDesk` 进程模块列表里、`get_state` 同步命令超时、`1+1` 正常返回 2 这几条只能凭脚本与会话记录，本次只读审议无法独立复现（与发现 2 同源）。
- CRLF 与行数已核对：`VERIFICATION.md` 2383/2383、`rust/README.md` 1874/1874，无孤立 LF/CR；README 结尾无多余空行（只有 VERIFICATION 多一行空行，见发现 1）。
- `## 对照实验` 计数用 python 逐个「轮次段」扫过：本轮只新增 1 个标题、层级 `##` 与 rev56 相同，未破坏既有结构。

### 必须修改项（若有）

无阻断项。8 条全是低/中级别文档与留档项：发现 1（末尾空行）与发现 4/5（两处数字口径）改动量都是一两行，建议本轮顺手收；发现 2（缺三份留档）建议补上，其余记入 NOTE。

### 结论

**PASS WITH NOTES** — 高 0 项、中 1 项、低 7 项。改动面干净（只有 `VERIFICATION.md` 与 `rust/README.md`，无代码、无多余文件），换行仍是全 CRLF，新增段的标题层级、`## 对照实验`、`未验证` 三件套与上一轮同构；文档里的脚本名/体量（13 个全在，`env` 245/230 行）、`jobself.py` 的自查输出（`LimitFlags=0x2000 KILL_ON_JOB_CLOSE`、`ActiveProcessLimit=0`、`UIRestrictions=0x0`）、`tsbx.dll` 路径（1,419,032 B）、WebView2 三个版本目录、临时日志的 14 行 / 0 行分布都与实测对上，A/B 表与对照实验 bullet 完全自洽，`13/13 = 5+8`、`8 = 6+2`、README 与 VERIFICATION 无互相矛盾，也没有「Bash vs PowerShell」的残留表述。剩下的是一条中级别（核心测量无落盘留档）和七条低级别（末尾空行、`IsProcessInJob` 归属、`SANDBOX_*` 同值口径、README 282 ms 混入 13/13 区间、根因段黑盒断言语气、日志 1.6 s / 「一行都没有」措辞、rev55+rev56 NOTE 条数）。

### 审议后修复（rev57）

- 发现 1（低，末尾空行）：`VERIFICATION.md` 末尾空行删掉，`git diff --check` 干净。
- 发现 2（中，核心测量无留档）：补了三份真实留档并引用 —— `rev57_trial2.out`（`trial2.ps1` 复跑 8/8，571–925 ms）、`rev57_trial1.out`（`trial.ps1` 复跑 CFG1–CFG4，548–615 ms）、`rev57_ab.out`（同进程 A/B 复跑：t+70 s `activate` 370 ms 成功 → 调用结束后 `hibernate` 成功、`activate` `0x80080005`）。复跑把「`close_fds=False` + 继承 stdio」那组换成 `CREATE_NEW_CONSOLE` / `DETACHED_PROCESS`（继承 stdio 会让 MuseDesk 拿到工具的输出管道、脚本回显被挂住；首跑它在调用存活时是通过的），文中已写明。
- 发现 3（低，`IsProcessInJob` 归属）：改标 `verify-shell/jobinfo.py`；脚本清单补 `jobinfo.py` / `js.mjs` / `m4r57_p2.mjs` / 留档三份与 `wct*.py` 未用的说明。
- 发现 4（低，环境变量 diff 口径）：改成「公共键 12 个不同（含 `BASH_ENV`、`SANDBOX_IPC_TRACE_PARENT`、`CODEBUDDY_CONVERSATION_MESSAGE_ID` / `CODEBUDDY_SAFE_DELETE_REPORT_PATH`）；只 PS 2 个（`WECOM_CLI_*`）；只 Bash 13 个；36 个 `WORKBUDDY_*` 与 `CHROME_CRASHPAD_PIPE_NAME` 同值，`SANDBOX_*` 除 `SANDBOX_IPC_TRACE_PARENT` 外同值」。
- 发现 5（低，README 282 ms 混进 13/13 区间）：改成 `13/13 activations succeed (561-995ms; the 282ms sample is the t+70s A/B in that same run)`。
- 发现 6（低，推断写成事实）：根因段标「（黑盒归因，未反编译 `tsbx.dll`）」，把因果链写成「推断的因果链」并列出三条一手事实；「手点启动不受影响」与「1–2 s」都标了推断。
- 发现 7（低，日志数字）：改成「目标账号 `acct-1a28888b60a-1` 14 行、从日志首行起约 0.9 s（`wv2_ps3/ps4.txt`）；调用结束后（`wv2_ps2.txt`）只有启动账号 `acct-1a28888b5ad-0` 的 14 行、目标账号 0 行」。
- 发现 8（低，NOTE 条数口径）：改成「rev55 的 2 条 NOTE + rev56 的 4 条 NOTE」。
- NOTE 里「`env_*.txt` 含明文凭据」已注意：`REVIEW.md` 与 commit 不复述任何值；临时日志（`wv2_*.txt` / `md_out.txt`）仍在 `%TEMP%`，未进仓库。
- 数字更新：存活期 25/25（13 首跑 + 12 复跑），结束后 9 次失败（6 次卡死、3 次 `0x80080005`）。

## rev58：P8.38（闭合 rev55 / rev56 的 6 条 NOTE）审议

独立审议者：general-purpose sub-agent（只读，未改仓库任何文件；评审期留档 `verify-shell/rev58_review_cargo.out` / `rev58_review_smoke.out` / `rev58_review_bak_G1.out` / `rev58_review_bak_G3.out`）。审议对象：工作区未提交 diff（8 文件，+290/−39，branch main，HEAD `456a9d0`），文件：`rust/crates/musedesk-runtime/src/executor.rs`、`rust/crates/musedesk-runtime/src/video.rs`、`rust/crates/musedesk-runtime/tests/p8_video.rs`、`rust/apps/desktop/src/bot_cmds.rs`、`rust/apps/desktop/src/video_site.rs`、`DESIGN-video.md`、`VERIFICATION.md`、`rust/README.md`。本轮按指示**没有**启动 `MuseDesk.exe`、没有访问 muse.ai 或网络，真站部分只做留档核对。

## 核查事实

- **改动面**：`git --no-pager diff --stat` = 8 files, 290 insertions(+), 39 deletions(-)，与声明一致；`--numstat` = `11 1 DESIGN-video.md` / `32 2 VERIFICATION.md` / `21 0 rust/README.md` / `50 4 bot_cmds.rs` / `46 5 video_site.rs` / `55 25 executor.rs` / `7 1 video.rs` / `68 1 p8_video.rs`（合计 290/39 ✓）；`git status --porcelain=v1` 只有这 8 条 ` M`（无新增/未跟踪/删除）；`git diff --check` 干净（无空白告警、无 EOF 空行告警）；`core.autocrlf` 的 CRLF 警告是检出转换提示，不影响 diff。
- **NOTE 1（poll sleep 钳制）属实**：`executor.rs:2275-2276`（busy 分支 `sleep(Duration::from_millis(cfg.poll_ms).min(remaining))`，`remaining = deadline.saturating_duration_since(Instant::now())`）与 `:2282-2283`（循环尾 `if !task.status.is_terminal()` 内同式）两处都在；submit busy 退避 clamping（`:2155-2175`）上一轮已有。**不会热转**：循环顶 `Instant::now() >= deadline` 在 `:2240`（poll）/`:2139`（submit），`min(remaining)=0` 时 `sleep(0)` 后回到顶端立刻走 `video_timeout`；busy 分支 `continue` 也回到 `:2195` 顶端。doc 引用 `executor.rs:2272-2283` 覆盖 busy 分支注释到循环尾，成立。
- **NOTE 2（`remote_id` 为空不 Cancel）代码与声明一致，但语义有回退**：`cancel_remote_if_started`（`executor.rs:2410-2418`）确为 `if task.remote_id.is_some()` 才发 `Cancel`，三个调用点都在（submit 循环取消 `:2129`、poll 循环取消 `:2232`、`video_timeout` `:2440`）。但 v2 聊天流（真站 `submit_script`）**submit 根本不回 remoteId**：`video_site.rs:89` 只返 `{status:"processing",progress:0}`，`task_from` 的 `t.remote_id = v.get("remoteId")…` 得到 `None`；`absorb_video`（`executor.rs:2968-2972`）只在 `snap.remote_id.is_some()` 时覆盖，`VideoTask::queued` 里 `remote_id: None`（`video.rs:159`）。poll 脚本在气泡出现前（`video_site.rs:125 / :135 / :142` 的 `processing 10/20/40`）也**不带 remoteId**，只有 `pick` 找到视频气泡后（`video_site.rs:144-167`）才带 —— 真站 M4 事件顺序（20% → 40% → 20% → 60% → completed）与探针 `m4_probe_scripts.out` 的 `poll_none => {…remoteId…}` / `poll_miss => {processing,40}`（无 remoteId）都说明：**整个生成阶段 `task.remote_id` 都是 `None`**。因此 poll 侧取消与 poll 侧超时都不再发 `Cancel`，桌面 `cancel_script` 的 stop 点击不再发生（`bot_cmds.rs:1090-1091` 走不到），站点继续生成；下一步 submit 会撞 `video_site.rs:70-72` 的 busy 守卫 → Busy 退避到超时。单测看不到是因为 `MockVideoDriver::submit`（`video.rs:407-416`）在 submit 就硬塞了 `remote_id = Some("remote-1")`，与桌面 `submit_script` 的真实返回不一致；现有 `video_generate_cancel_flag_marks_the_task_cancelled`（`p8_video.rs:657-687`）靠它才拿到 `cancel == 1`。详见发现表 1。
- **NOTE 3（超时/失败关灯箱）属实**：`VideoAction::CloseLightbox { account_id }`（`video.rs:249-251`，label `close_lightbox` 见 `:262`）；`video_timeout`（`executor.rs:2432-2455`）在 `:2441` 发一次，`fail_video`（`:2380-2405`，签名新增 `runner: &R`）在 `:2388` 经 `dismiss_video_lightbox`（`:2422-2426`）发一次；`fail_video` 调用点共 6 处（`:2179`、`:2204`、`:2222`、`:2279`、`:2311`、`:2315`）全部传了 `runner`（grep 无漏）；返回值统一 `let _ =` 丢弃，**没有循环/递归**（两个助手只做一次 `runner.video`，失败也只返回 `NodeFail`）。desktop 侧 `CloseLightbox` 分支 `bot_cmds.rs:1101-1114` 走 `video_eval_raw` + `CLOSE_LIGHTBOX_SCRIPT`（10 s），返回 `VideoReply::Task(task_from(&raw,"close_lightbox")?)`——`CLOSE_LIGHTBOX_SCRIPT`（`video_site.rs:234`）返回 `{closed:…}` 既无 `status` 也无 `error`，`task_from`（`video_site.rs:241-286`）走默认 `processing` 快照，`Ok(VideoReply::Task)` 正常，不会 `Err`。
- **NOTE 4（`video_eval` 拆分）属实**：`bot_cmds.rs:1127-1134` `video_eval` → `video_eval_with(..., true)`；`:1139-1146` `video_eval_raw` → `video_eval_with(..., false)`；`:1148-1181` `video_eval_with` 里 `ensure_video_page` 包在 `if ensure_page`（`:1174-1176`）。`video_download` 收尾 `:1204` 与 `CloseLightbox` 分支 `:1104` 都走 raw。**raw 仍取 per-account turn lock（`:1166-1169` `account_turn_lock(account_id).lock()`）并 `activate_window`（`:1171`，在 `if ensure_page` 之前）**，与声明一致；`video_download` 自身不持锁，顺序调用 `video_eval`/`video_eval_raw`，无重入。
- **NOTE 5（`HAS_PROMPT_SCRIPT` 只认 composer）属实**：`video_site.rs:54` 只剩 `textarea[data-hatch-composer-prehydration-input]`，无 `|| document.querySelector('textarea')`；唯一消费方 `has_composer`（`:303-308`）→ `ensure_video_page`。`SITE_SCRIPT_VERSION = 3`（`video_site.rs:37`），`submit_script` / `poll_script` 的 `var v = {ver}` 随之输出 3，`rev58_probe_and_cancel_report_the_truth`（`:442-467`）钉住版本与脚本文案。
- **NOTE 6（`cancel_script` 无 stop 回 `not_running`）属实**：`video_site.rs:192` `return { status: "not_running", remoteId: {rid} }`；desktop Cancel 分支 `bot_cmds.rs:1094-1098` 见 `not_running` 回 `VideoError::Config("cancel: no stop button on the page (nothing is generating)")`；executor 三个 Cancel 调用点一律 `let _ =` 丢弃回复，**无行为影响**（单测里 `VideoRunner::video` 的 Cancel 臂走 `MockVideoDriver`，不经过桌面分支）。
- **`cargo test --offline`（在 `rust/` 下独立复跑，留档 `verify-shell/rev58_review_cargo.out`）**：`rc=0`，计数 `0 / 35 / 26 / 6 / 23 / 13 / 4 / 26 / 13 / 32 / 17 / 13`，与声明和 `rev58_cargo_test.out` 逐项一致（desktop 26 = `video_site::tests` 9 + 其他 17；`p8_video` 17）；**无任何编译 warning**（只 grep 到 cargo 自身的 `config` deprecation 提示）；`p8_video` 17 条名字与新增两条 `video_generate_poll_sleep_never_overshoots_the_deadline` / `video_generate_failure_closes_the_lightbox` 对得上；`video_site::tests` 9 条（`submit_/poll_/cancel_/rev58_probe_/download_/task_from_maps/task_from_reads/rev56_guards/chat_url_of`）。
- **smoke**：`node rust/scripts/ui_smoke.mjs` → `331 passed, 0 failed, 331 total`，`rc=0`（留档 `verify-shell/rev58_review_smoke.out`），与声明一致。
- **对照实验留档**：`p838_cf_G1..G6.out` 六个都在，末尾 `test result` 逐个对得上声明：G1 `16 passed; 1 failed`（`video_generate_busy_backoff_never_overshoots_the_deadline`，`assertion 2 == 0` + 动作序列里确有 `cancel`）、G2 `16 passed; 1 failed` `finished in 10.20s`（panicked `poll sleep overshot the 1s deadline: 10.1051614s`，10.20 s 数字成立）、G3 `16 passed; 1 failed`、G4 `8 passed; 1 failed; 17 filtered out`（desktop 共 26 ✓）、G5 `7 passed; 2 failed; 17 filtered out`、G6 `14 passed; 3 failed`；红测名字与文档列的一致。
- **对照实验独立复跑**：跑前 `sha256sum` = `a26d04aaacd65a91…`（video_site.rs）/ `7b75a1629a12feeb…`（executor.rs）；`python verify-shell/p836_cf_rev58.py G1` → `16 passed; 1 failed`（`video_generate_busy_backoff_never_overshoots_the_deadline`）、`G3` → `16 passed; 1 failed`、`G5` → `7 passed; 2 failed`（`rev58_probe_…` + `cancel_script_clicks_the_composer_stop_button`），每组都打印 `restored … identical: True`（两份都是 True）；跑后两个文件 sha 仍为 `a26d04aa…` / `7b75a162…`，`git diff -- video_site.rs executor.rs | sha256sum` = `3c46384c6d985dc11d2fd0ddd49a5426bc5510a03da92cf7233f3a207ed81016`，与声明前缀 `3c46384c…` / 后缀 `…ed81016` 逐字一致，`git status` 仍 8 条 ` M`。G2 / G4 / G6 只核留档未复跑。
- **备份与产物**：`video_site.rs.p838r58.bak` 27,003 B sha `a26d04aaacd65a91…`、`executor.rs.p838r58.bak` 140,981 B sha `7b75a1629a12feeb…`，两份与工作区当前文件 **sha 完全相同**；`rev58_cargo_test.out` / `rev58_smoke.out` 存在且末尾 `EXIT=0`、`331 passed, 0 failed` 对得上；`verify-shell/p836_cf_rev56.py` docstring 第 6 行已是 `[backup|restore|G1|G2|G3|G4]` 且 `:93` 确有 `elif mode == "G4"`（小清理属实）。
- **文档引用行号逐个核对（grep 实测，全部命中）**：`executor.rs:2272-2283`（busy 注释 → 循环尾 sleep）、`:2380`（`fn fail_video<R: NodeRunner>`）、`:2410`（`fn cancel_remote_if_started`）、`:2432`（`fn video_timeout`）；`video.rs:249`（`CloseLightbox {`）；`bot_cmds.rs:1094`（`not_running` 判定）、`:1101`（`VideoAction::CloseLightbox` 臂）、`:1139`（`fn video_eval_raw`）、`:1148`（`fn video_eval_with`）、`:1204`（`video_eval_raw(… CLOSE_LIGHTBOX_SCRIPT …)`）；`video_site.rs:37`（`SITE_SCRIPT_VERSION: u32 = 3`）、`:54`（`HAS_PROMPT_SCRIPT`）、`:192`（`return { status: "not_running", … }`）；`p8_video.rs:598`（`fn video_generate_poll_sleep_never_overshoots_the_deadline`）、`:631`（`fn video_generate_failure_closes_the_lightbox`）。
- **换行 / EOF（python `newline=''` 统计）**：`VERIFICATION.md` 430,112 B / 2413 行 = 2413 CRLF、0 LF、0 孤立 CR，结尾 `。\r\n`（无多余空行）；`rust/README.md` 1895 行 = 1895 CRLF、0 LF、0 CR，结尾 `red).\r\n`；`DESIGN-video.md` 409 行全 LF、`REVIEW.md` 3415 行全 LF、`executor.rs` 3425 行 / `video.rs` 977 行 / `p8_video.rs` 1093 行 / `bot_cmds.rs` 1963 行 / `video_site.rs` 547 行 全 LF 且无孤立 CR，全部符合要求。
- **文档段落**：`VERIFICATION.md` 新增 `### 第四十二轮（P8.38）`（`:2385`）、`## 对照实验`（`:2399`）、`### 未验证 / 已知缺口（P8.38 后）`（`:2409`），结构同 rev56；两条旧 bullet 的括注分别写「**两条均已在 P8.38 闭合**」（`:2338`，该 bullet 实列 2 条 ✓）与「**四条均已在 P8.38 闭合**」（`:2339`，该 bullet 实列 4 条 ✓），与代码逐条对得上（除发现 1 的语义回退）；`DESIGN-video.md` 新增 `## 13.`（`:401`）接在 §12 之后，无重号（§11 `:369`、§12 `:378`、§13 `:401`），§12 的「未修 NOTE」行 `:399` 已带闭合括注；`rust/README.md` 新段 `:1705` 在 `### Next (P7+)`（`:1726`）之前，描述的 6 条改动 / 版本 2→3 / 25→26 / 15→17 / 331 / G1–G6 1/1/1/1/2/3 / 备份 27,003 B + 140,981 B 与实测一致。
- **真站声明**：本轮文档写「没有拉真壳、没有访问 muse.ai」，我这边同样没访问；文档引用的 `close_lightbox => {closed:true,via:"button"}` / `after => {lb:false,base:1}` 确实在 rev56 留档 `verify-shell/m4_probe_scripts.out` 第 5 / 6 行，不是本轮新编的。**没有**把没跑过的真站行为写成跑过（明确写了 desktop `not_running` 分支「只在单测 / 编译层验证」）。
- **评审期副作用**：复跑 G1 / G3 前先把 `p838_cf_G1.out` / `G3.out` 备份到 `rev58_review_bak_G*.out` 并已还原原字节；**`p838_cf_G5.out` 被本次复跑覆盖（结果计数与声明相同：`7 passed; 2 failed; 17 filtered out`，只有编译/执行耗时行可能不同）**，已在 NOTE 里记明；仓库内 8 个文件的 sha 与跑前逐个相同，未新增/修改/删除仓库文件。

## 发现表

| 编号 | 级别 | 文件:行 | 问题 | 处置 |
| --- | --- | --- | --- | --- |
| 1 | 中 | `executor.rs:2410-2417`（调用点 `:2230-2232`、`:2440`） | `cancel_remote_if_started` 把 `task.remote_id.is_some()` 当「任务已在站点上启动」的判据，但 v2 聊天流里 submit 脚本不回 remoteId（`video_site.rs:89`），poll 脚本在气泡出现前（`video_site.rs:125/135/142`）也不回 remoteId，`absorb_video`（`executor.rs:2970-2972`）只在 `Some` 时覆盖、`VideoTask::queued` 里 `remote_id: None` → **整个生成阶段 `remote_id` 恒为 `None`**（真站 M4 事件 20%→40%→20%→60% 与 `m4_probe_scripts.out` 的 `poll_miss => {processing,40}` 均无 remoteId）。结果：poll 侧用户取消与 poll 侧超时都不再发 `Cancel`，`cancel_script` 的 stop 点击不再发生，生成在站点上继续跑，下一次 submit 会撞 `video_site.rs:70-72` 的 busy 守卫退避到超时 —— 相对 rev56 是行为回退；单测被 `MockVideoDriver::submit`（`video.rs:414` 直接发 `remote-1`）掩盖 | **建议本轮提交前修**：判据改成「submit 已返回」而不是「remote_id 已知」，如 `if task.remote_id.is_some() \|\| !matches!(task.status, VideoStatus::Queued \| VideoStatus::Submitting)`（submit 循环里 `task.status` 恒为 `Submitting`，见 `executor.rs:2123`；submit 成功后桌面回 `{status:"processing"}` 变 `Processing`），或给助手加 `started: bool`（submit 循环 false，poll 循环 / poll 侧 timeout true）；并补一条「submit 快照无 remoteId + poll 期间取消 → 仍发 `cancel`」的测试（`VideoRunner` 加个「submit 去掉 remote_id」的开关即可，现有 4 个失败队列就是这种写法） |
| 2 | 低 | `executor.rs:2388`（`fail_video` → `dismiss_video_lightbox` → `bot_cmds.rs:1104` → `:1171`） | 失败路径**无条件**发 `CloseLightbox`，连 submit 阶段就失败（`Auth` / `SiteChanged` / config，此时不可能有灯箱）也发；desktop 侧 `video_eval_raw` 一样会 `activate_window`（`theater_cmds.rs:87-102`：`ensure_account_window` + `apply_rect` + `hide_other_account_windows` + `show` + `set_focus`），会把正在看别的号的窗口切走并抢焦点。功能无害、无循环（回复 `let _ =` 丢弃） | 记 NOTE；建议只在任务进过 poll（`!matches!(task.status, Queued \| Submitting)`）才关灯箱，或在 `executor.rs:2376-2379` 注释里写明这个抢焦点副作用 |
| 3 | 低 | `DESIGN-video.md:397`、`:364`、`VERIFICATION.md:2336`、`:2316` | 历史小节里残留现在时断言：「`SITE_SCRIPT_VERSION` 现为 2」（DESIGN `:397`、VERIFICATION `:2336`）、「`SITE_SCRIPT_VERSION = 1`（M4 之后是 2，见 §12）」（DESIGN `:364`）、「（`HAS_PROMPT_SCRIPT` 仍保留回退，未改）」（VERIFICATION `:2316`）—— 与工作区现状 `SITE_SCRIPT_VERSION = 3` 及已收紧的 `HAS_PROMPT_SCRIPT` 矛盾（§13 / 第四十二轮写的是 2→3） | 记 NOTE；建议各加一句括注「（P8.38 后为 3 / 已收紧，见 §13 / 第四十二轮）」 |
| 4 | 低 | `DESIGN-video.md:399` | 括注写「以上四条与 §11 的两条 NOTE 已在 §13 / P8.38 闭合」，但该 bullet 实际只列 **3** 条（超时/失败不关灯箱；`video_download` 关灯箱走 `video_eval`；`HAS_PROMPT_SCRIPT` 回退任意 `textarea`），第四条（`cancel_script` 无 stop 也回 `cancelled`）DESIGN 里根本没写（只在 VERIFICATION `:2339` 那条）；且 §11 正文没有标 NOTE 的条目，「§11 的两条 NOTE」实际指 rev55 审议的 2 条 | 记 NOTE；改成「以上三条 + `cancel_script` 的 `not_running`，连同 §11 对应的两条 rev55 NOTE，6 条已在 §13 / P8.38 闭合」 |
| 5 | 低 | `rust/crates/musedesk-runtime/src/video.rs:267-268`、`:247-248` | `VideoReply` 文档注释仍写「a task snapshot for `Submit` / `Poll` / `Cancel`, the mp4 bytes for `Download`」，现在 `CloseLightbox` 也回 `VideoReply::Task`（`bot_cmds.rs:1110-1113`）；`CloseLightbox` 的注释写「used after a failure / timeout and after a download」，但 executor 下载成功并不发它（只有 desktop `video_download` 内部 `video_eval_raw` 关，`bot_cmds.rs:1204`），措辞小偏差 | 记 NOTE；一行注释补上 `CloseLightbox`、把「after a download」改成「desktop 侧下载收尾另走脚本」 |
| 6 | 低 | `rust/README.md:1705` | 新段编号 "Forty-first pass"，但 39 = rev55、40 = rev56，中间 rev57（P8.37）在 README 里没有 pass 段却被跳过；VERIFICATION 里 rev57 是第四十一轮、rev58 是第四十二轮，两套轮次号现在差 1 | 记 NOTE；README 改 "Forty-second pass" 或注明「rev57 为纯文档 / 环境归因轮，不计 pass」 |

## NOTE（不阻塞）

- **`video_eval_raw` 的锁与激活**：`bot_cmds.rs:1166-1169` 仍取 `account_turn_lock(account_id)`（poison 时 `into_inner`），`:1171` 仍 `activate_window`；与 `video_eval` 共用一套，只跳过 `ensure_video_page`（`:1174-1176`）。
- **`not_running` 的 Cancel 回复**：executor 三处 `Cancel`（`executor.rs:2412`）和 `CloseLightbox`（`:2423`）都用 `let _ =` 丢弃。桌面 Cancel 臂从 `Ok(Task)` 改成 `Err(Config)` 对运行期无影响；若将来有调用方要看 Cancel 结果，记得这个 `Err` 表示「站点上没有 stop 按钮」而不是「取消失败」。
- **`CloseLightbox` 桌面臂的 `VideoReply`**：`raw` 是 `{closed:bool}`，`task_from` 无 `status`/`error` → 默认 `processing` 快照，`Ok(VideoReply::Task)`；`task_id` 是字面量 `"close_lightbox"`，不进任何任务表，干净。
- **`fail_video` 的 6 个调用点**（`executor.rs:2179/2204/2222/2279/2311/2315`）都传了 `runner`；`video_timeout` 3 个调用点（`2140/2157/2241`）传的也是同一个 `runner`，没有 `dead runner → 递归` 的可能（`dismiss_video_lightbox` 内部只调一次 `runner.video`，返回 `Result` 被丢弃，helper 本身不调用 `fail_video`）。
- **download 的重试 sleep 仍未按 deadline 钳制**（`executor.rs:2308`，`Io` 重试时 `sleep(poll_ms)`）——不属于本轮 6 条 NOTE，download 阶段本来也没有 deadline 检查（desktop 自己 120 s 超时）；顺手提一下，不算新问题。
- **`p8_video.rs:616-619` 的时间断言余量**：钳制后实测 ~2.0 s（两次 attempt 各 ~1 s），阈值 `< 5 s`，未钳制实测 10.1 s；余量 3 s，很慢的机器理论上可能抖，但目前稳。
- **`video_generate_busy_backoff_…` 的期望改动合理**：submit 一直 busy 没拿到 remote-id，`cancel == 0` 与 `close_lightbox == 2` 与「submit 阶段没启动、失败仍关灯箱」一致（这是发现 1 想要的语义，只是 poll 阶段不该同样抑制）。
- **备份与 `p836_cf_rev58.py`**：脚本默认 `backup` 会覆盖 `.bak`，本次评审只跑了 `G1` / `G3` / `G5` 并确认 `restored identical: True`，`.bak` 没被重写（27,003 B / 140,981 B、sha 与工作区文件一致）。
- **`p838_cf_G5.out` 被评审复跑覆盖**（结果计数相同，仅耗时/编译行可能不同）；`p838_cf_G1.out` / `G3.out` 已还原成评审前的字节（副本在 `rev58_review_bak_G1.out` / `_G3.out`）。
- **`cargo test` 需在 `rust/` 下跑**（仓库根无 `Cargo.toml`），与文档约定一致；本轮无新增/遗留 warning。

## 必须修改项（若有）

无阻断项。**发现表 1（中，`cancel_remote_if_started` 的 `remote_id.is_some()` 判据在 v2 聊天流下把整个生成阶段的 Cancel / 超时取消都吞掉）建议本轮提交前修掉**：改动 1 个表达式 + 1 条单测（3 行量级），否则 NOTE 6 的 `not_running` 分支与 rev56 的「取消能停站点生成」在真站上实际不会触发；修完请把发现 1 里那句「只有 `remote_id.is_some()` 才发 Cancel」的文档措辞与 DESIGN §13 / VERIFICATION 第四十二轮第 2 条同步。发现 2–6 可随后处理。

## 结论

**PASS WITH NOTES** — 高 0 项、中 1 项、低 5 项。6 条 NOTE 的代码落点逐条对上（poll sleep 两处钳制、`cancel_remote_if_started` 三处共用、`CloseLightbox` 动作 + `video_timeout` / `fail_video` 两条路径、`video_eval_raw` 拆分且仍持锁激活、`HAS_PROMPT_SCRIPT` 收紧、`cancel_script` 回 `not_running`、`SITE_SCRIPT_VERSION = 3`），行号引用全部命中，全量 Rust 测试（0/35/26/6/23/13/4/26/13/32/17/13，无 warning）与 smoke（331/0）独立复跑全绿，G1/G3/G5 独立复现且工作区前后 sha / diff sha 一致，备份体量、G2 的 10.20 s、换行与 EOF、文档段落与真实留档（`m4_probe_scripts.out`）均核实无误；唯一的实质问题是「`remote_id.is_some()` 不等于『任务已在站点启动』」——在 v2 聊天流里它把生成阶段的取消与超时取消一起关掉了，属行为回退，需按发现 1 的写法修正，另附 5 条文档 / 注释级小项。

### 审议后修复（rev58）

- 发现 1（中，`cancel_remote_if_started` 的 `remote_id.is_some()` 判据在 v2 聊天流下吞掉生成阶段的 Cancel / 超时取消）：新增 `Executor::video_started(task)`（`executor.rs:2411`）= `task.remote_id.is_some() || !matches!(task.status, VideoStatus::Submitting | VideoStatus::Queued)`，`cancel_remote_if_started`（`:2418`）与 `dismiss_video_lightbox`（`:2432`）都改用它；`VideoRunner` 加 `submit_no_remote` 开关与 `submit_without_remote_id()`（submit 快照 `remote_id = None`），新测试 `video_generate_cancel_still_sent_while_generating_without_remote_id`（`p8_video.rs:645`）：submit 无 remoteId + `Processing`，timeout 与用户取消两条路径都 `cancel == 2`、`close_lightbox == 2`；`video_generate_busy_backoff_never_overshoots_the_deadline` 相应改为 `cancel == 0`、`close_lightbox == 0`（submit 阶段没启动，也没开过灯箱）。
- 发现 2（低，submit 阶段失败也无条件 `CloseLightbox` 会 `activate_window` 抢焦点）：`dismiss_video_lightbox` 同样以 `video_started` 门控，submit 阶段失败不发；`executor.rs:2428-2431` 注释写明原因。
- 发现 3（低，历史小节残留现在时断言）：`VERIFICATION.md:2316`「`HAS_PROMPT_SCRIPT` 仍保留回退，未改」→「当时仍保留回退，P8.38 已收紧」；`:2336` 与 `DESIGN-video.md:397`「`SITE_SCRIPT_VERSION` 现为 2」→「当时为 2（P8.38 后为 3）」；`DESIGN-video.md:364`「`= 1`（M4 之后是 2）」补「P8.38 后为 3，见 §13」；`DESIGN-video.md:384` 表里 `HAS_PROMPT_SCRIPT` 的任意 `textarea` 回退加「v2 时……，P8.38 后只认前者」。
- 发现 4（低，`DESIGN-video.md:399` 括注「以上四条」实列 3 条）：该 bullet 补上第 4 条「`cancel_script` 找不到 stop 也回 `cancelled`（无害）」，括注改为「以上 4 条与 rev55 遗留的两条（poll sleep 未按 remaining 钳制、submit 阶段 `remote_id` 为空仍发 Cancel）已在 §13 / P8.38 闭合」。
- 发现 5（低，`VideoReply` / `CloseLightbox` 注释）：`video.rs:268` 改为「a task snapshot for `Submit` / `Poll` / `Cancel` / `CloseLightbox`, the mp4 bytes for `Download`」；`CloseLightbox` 注释改为「no task context, used after a failure / timeout（desktop 下载路径读完 bytes 后自己关灯箱，executor 下载成功不发）」。
- 发现 6（低，README 新段编号）：改为 `Forty-second pass` 并注明 `Forty-first pass`（rev57）是 `0x80080005` 环境排查、`VERIFICATION.md` round 41、无代码改动，与 VERIFICATION 轮次对齐。
- 数字更新：`p8_video` 15 → 18（三条新测试：poll sleep、cancel still sent without remote id、failure closes the lightbox）；`cargo test --offline` 重跑 `0 / 35 / 26 / 6 / 23 / 13 / 4 / 26 / 13 / 32 / 18 / 13`、EXIT=0（`verify-shell/rev58_cargo_test.out`）；对照脚本改 G1–G7 并重跑：**1 / 1 / 1 / 1 / 1 / 2 / 3 红**（G1 = `video_started` 回 `remote_id.is_some()` → `video_generate_cancel_still_sent_while_generating_without_remote_id`；G2 = `video_started` 恒 `true` → busy backoff；G3 = poll 尾 sleep 去钳制 → poll sleep，10.19 s；G4 = `fail_video` 去 dismiss → failure closes；G5 = 探针回退 → `rev58_probe_…`；G6 = cancel 回 `cancelled` → 2 红；G7 = `video_timeout` 去 dismiss → 3 红），备份重做 `video_site.rs` 27,003 B `a26d04aa…` / `executor.rs` 141,651 B `4a5fdd4f…`，跑前/跑后 diff sha `2103062ca83d82eb…d2cf849866`，每组 `restored identical: True`。
- 文档同步：`VERIFICATION.md` 第四十二轮第 1–3 条、测试计数、`## 对照实验`（G1–G7、备份体量 / sha）、缺口段；`DESIGN-video.md` §12 陈旧断言 + §13 判据 / 行号；`rust/README.md` 新段（`Forty-second pass`、`video_started`、计数 18、G1–G7）。
- 未动（NOTE 保留）：`video_eval_raw` 仍取 `account_turn_lock` 并 `activate_window`；download 重试 sleep 未钳制（不属本轮 6 条）；`p8_video` 时间断言余量 ~3 s；`not_running` 的 Cancel 回复被 `let _ =` 丢弃无影响；仍无真壳 / 真站复核。

## rev58 M4：P8.38 真壳 / 真站复验（第四十三轮，文档轮）审议

独立审议者：general-purpose sub-agent（只读，未改仓库任何文件；留档 `verify-shell/rev58_m4_review.md`）。审议对象：工作区未提交 diff（2 文件：`VERIFICATION.md`、`rust/README.md`，无代码改动），即 `VERIFICATION.md` 第四十三轮段 + 第四十二轮末尾括注、`rust/README.md` `Forty-third pass` 段；核对留档 `verify-shell/p838_probe0.out` / `p838_m4_cancel.out` / `p838_m4_timeout.out` / `p838_m4_after.out` / `p838_m4_state.json` / `p838_m4_state_b.json` / `p838m4_accounts.backup.json` / `p838_m4_cancel.mjs` / `p838_m4_timeout.mjs` / `p838_probe0.mjs` / `run_p838_launch.sh`，以及盘上 `accounts.json`、`workspace/projects`、两份 `DevToolsActivePort`、进程表。

本轮只审文档改动，未改仓库内任何文件。核对了 `git status` / `git diff` / `git diff --check`、rev58 源码（`video_site.rs`、`executor.rs`、`bot_cmds.rs`）以及 `verify-shell/` 下全部留档：`p838_probe0.out`、`p838_m4_cancel.out`、`p838_m4_timeout.out`、`p838_m4_after.out`、`p838_m4_state(_b).json`、`p838m4_accounts.backup.json`、三个 `.mjs` 与 `run_p838_launch.sh`；并核了当前盘上的 `accounts.json` / `workspace/projects` / `DevToolsActivePort` / 进程表。

结论是核心证据基本对得上：项目 / 任务 / 账号 / bot id、`durationSec 5` / `aspect 9:16` / `pollMs 1500` / `timeoutSec 120|8`、prompt、`progress 20|40`、`base=2` / `bubbles=2` / `bubbles:4`、after.out 的 6 个时刻与正文、exe 尺寸与 sha256、`accounts.json` 902 B sha256 `6d7fcd6c4528783c…` 及还原现状、`workspace/projects` 为空、无 MuseDesk 残留及 6 个 `msedgewebview2.exe` 挂在 SearchHost 下，均与留档 / 现状一致；CRLF 保持、`git diff --check` 干净、仓库只有 `VERIFICATION.md` 与 `rust/README.md` 两个文件被改。问题集中在取消那一跑的 stop 时刻与 FINAL 时刻写错、以及把"站点 stop 停不掉已入队生成"从一次观测写成了普遍结论。

## 发现

| # | 级别 | 位置 | 问题 |
| --- | --- | --- | --- |
| 1 | 中 | `VERIFICATION.md:2428`；`rust/README.md:1740-1741` | 文档写「t+1.9 s `state=cancelled attempt=1`……DOM `stop` 已回 0」和「t+2.8 s FINAL」，与留档矛盾：`p838_m4_cancel.out:9` 该行是 `t+1.9s state=cancelled attempt=1 stop=1 base=2 lb=false ta=1 bubbles=2 ev=7`（`stop=1`），`stop=0` 只出现在 `p838_m4_cancel.out:12` 的 `05:22:28 FINAL ... DOM={"stop":0,...}`。另 `t+2.8 s` 不可能：`p838_m4_cancel.mjs:137` 在 terminal（1.9 s，05:22:26）后 `await sleep(2000)` 才打 FINAL，按脚本与回显 FINAL 约为 t+3.9 s（05:22:28）。`rust/README.md:1740-1741` 的「`cancelled` at 1.9 s, the site stop button went 1 → 0」同样把 1→0 写在 1.9 s 处。建议改为「t+1.9 s `stop` 仍为 1；`05:22:28` FINAL 时 `stop=0`（t+1.9~3.9 s 之间采到 0）」，删掉「t+2.8 s」。 |
| 2 | 中 | `VERIFICATION.md:2440`、`VERIFICATION.md:2451`；`rust/README.md:1750-1751` | 把推断写成了站点结论：「**站点接单后点 stop 停不掉已入队的生成**（stop 只撤掉 composer 的等待态）」/「the site's stop button does not stop an already-accepted generation」。`p838_m4_after.out:1-10` 只给出聚合计数 `bubbles` 2→4、末条正文「And here's the second one…」（两条新气泡），没有逐个提交的映射；同段也写明「两次提交各一个」只是推断。而且被取消那次的提交（05:22:26）到 05:26:17 没有产出气泡（文档自己也写了），与「接单后 stop 停不掉」的普遍说法相冲突，`VERIFICATION.md:2450` 还拿「站点无气泡」当作 Cancel 生效的确认——两处口径相互矛盾。现有证据最多支持「超时那两次提交在 app 判超时并采样到 stop=0 后约 1.5 min 仍各产出气泡；被取消那次没有气泡（可能停在入队前，或 stop 在某个阶段有效）」，站点内部「stop 只撤掉 composer 等待态」无从由留档得出。建议把这两处及 README 改成带「推断 / 未确认」限定的观测句，去掉普遍性站点结论（或明确写出两种解释并存）。 |
| 3 | 低 | `VERIFICATION.md:2430`、`VERIFICATION.md:2434`；`rust/README.md:1742` | 因果措辞强于留档：「**Cancel 确实发出并点到了站点 stop**（`video_started` 判据在真站成立）」「t+5.8 s 看到 `stop=0`（站点 stop 被点掉）」「`cancel script` really clicks the site stop」。实际留档里两跑都没有记录 Cancel 动作的调用或返回值（`p838_m4_cancel.out` 只有 `project_cancel` 的 `{"ok":true,...}`；`p838_m4_timeout.out` 无 Cancel 记录），DOM 是 600/700 ms 轮询的合成样本；B attempt 2 的 `cancel_script` 返回 `not_running` 与 `VideoError::Config` 也是按源码路径推的而非回显。按 rev58 源码（`executor.rs:2411/2418/2444`、`bot_cmds.rs:1085-1099`）这条因果链是确定的，但文档宜标成「按代码路径推出 + 采样看到 stop 0」，或把 Cancel 返回值/动作补进留档；「`video_started` 判据在真站成立」改为「真站生成阶段 `status=Processing`、`remoteId=null`，按判据会发 Cancel，且取消成功」。 |
| 4 | 低 | `VERIFICATION.md:2444` | 文档写「`git diff --stat` 只有 `VERIFICATION.md` / `rust/README.md` / `REVIEW.md`」，实际 `git -C "E:/第二电脑/Muse desk/muse-desk" diff --stat` 只有 `VERIFICATION.md`（40+/1-）与 `rust/README.md`（24+）；`REVIEW.md` 未改（mtime 12:28，早于本轮 13:20 的运行；`git status` 亦只列这两个 M）。建议删掉 `/ REVIEW.md`。 |

## NOTE（不阻断）

- 其余数字 / id / 时刻逐条对过，均一致：`p838_probe0.out`（`activeAccountId acct-1a28888b5ad-0`、`hibernated: []`、`real-bot-A bot-1a288fa020f-0`、`real-judge-A bot-1a28e2bc45f-2`、页面对象含 `stop:false stopAll:0 composer:true lightbox:false`、`HAS_PROMPT_SCRIPT: true`）；`p838_m4_cancel.out` 的 `not_running` / `{"closed":false}` / t+0.6、1.2、1.9 s / 事件 / tasks.json 全字段；`p838_m4_timeout.out` 的 t+0.7、5.1、5.8、6.5、10.1、11.5、13.0 s、事件全文与 tasks.json 两条（`progress:20/40`、`remoteId:null`、`error:"timeout after 8s"`、attempt 2 warnings）；`p838_m4_after.out` 的 05:24:26/38/51…05:26:17 与两段正文（采样间隔 12–13 s，写"约每 12 s"可接受）；prompt / `durationSec 5` / `aspect 9:16` / `pollMs 1500` / `timeoutSec 120|8` 与两个脚本一致。
- 端口 53392 / 56411 与当前两份 `DevToolsActivePort` 内容一致（mtime 13:20:17/13:20:18，落在本轮运行窗口）。`MuseDesk pid 23808` 与「启动前删三处 `DevToolsActivePort` 残留」只在文档 / `edit_verif_rev58_m4.py` 里出现，原始留档没有（`run_p838_launch.sh` 只把 `musedesk_pid=$!` 打印到 stdout 未落盘），无法独立核对，但也无矛盾。收尾现状与文档一致：无 `MuseDesk` 进程；6 个 `msedgewebview2.exe` 的父进程是 SearchHost（pid 8760）；`accounts.json` 902 B sha256 `6d7fcd6c4528783cadea9e14eabb0a62dfe33d31aa86b27096a8967f9093fed9`，与 `verify-shell/p838m4_accounts.backup.json` 逐字节相同，`settings.activeAccountId = acct-1a28888b60a-1`；`workspace/projects` 为空目录。
- 文档改动范围与格式：`git status` 只有 `VERIFICATION.md`、`rust/README.md` 两个文件修改，无未跟踪文件；两文件全文 CRLF（bare LF = 0），新增段落同为 CRLF，`git diff --check` 退出 0；`###` 层级与既有轮次一致，README 的 `Forty-third pass` 段落插在 `### Next (P7+)` 前，风格与上一段一致。
- 第四十二轮那条 bullet 的括注与正文不冲突：原文说的是第四十二轮没拉真壳，括注只补第四十三轮已观测的三点，并保留「灯箱开着时的 `CloseLightbox` 仍未观测」，与第四十三轮「未覆盖」段一致。`SITE_SCRIPT_VERSION = 3` 与 `executor.rs:2411/2418/2444`、`bot_cmds.rs:1094`、`video_site.rs:192` 等被引行号未变（本轮无代码改动），无需更新。
- `DESIGN-video.md` 可不改：本轮无代码 / 设计改动，§13 已记录 rev58 行为；上一轮 docs-only 的 rev57（commit `456a9d0`）也未改 `DESIGN-video.md`，惯例一致。
- 文档已交代「无代码改动 → 无对照实验」「未重跑 cargo / smoke」以及测试痕迹清理（accounts.json 还原、两个测试项目删除、进程停止），与现状相符；未发现其他必须交代而遗漏的事项。

## 结论

**PASS WITH NOTES** —— 高 0 项、中 2 项、低 2 项。核心留档、id、状态与清理现状均对得上，但需修正 `VERIFICATION.md:2428` 的 `t+1.9 s stop=0` / `t+2.8 s FINAL` 与 `git diff --stat` 三文件表述，并把「站点 stop 停不掉已入队生成」和 stop 1→0 的因果降级为带限定的观测 / 推断。

### 审议后修复（rev58 M4）

- 中 1（取消那跑的 `stop` 时刻与 FINAL 时刻写错）：`VERIFICATION.md` 第四十三轮 A 段改为「t+1.9 s `state=cancelled`（这一拍 DOM 仍是 `stop=1`）；脚本 terminal 后再 `sleep(2000)`，05:22:28（约 t+3.9 s）FINAL 读到 `stop:0`，`stop` 1→0 落在 t+1.9–3.9 s 之间」；`rust/README.md` 同步（删 `cancelled at 1.9 s, the site stop button went 1 → 0`，改 `t+3.9 s FINAL read stop:0`）。
- 中 2（把「站点 stop 停不掉已入队生成」写成普遍结论、并与「站点无气泡 = 取消生效」自相矛盾）：站点侧段落与缺口段改为带限定的观测 —— 三次提交（1 取消 + 2 超时）后 `bubbles` 2→4，`after.out` 只有聚合计数、无逐个对应关系（「两次超时各一个」已标为推断）；明写「站点内部机制留档无法判定，不下『站点 stop 停不掉已入队生成』的结论」；取消那次只作「这段采样内未见气泡」；`rust/README.md` 同改（去掉 `the site's stop button does not stop an already-accepted generation`）。
- 低 1（因果措辞强于留档）：A / B 的结论改为「按 `video_started`（`executor.rs:2411`）此时会发 `VideoAction::Cancel`，desktop 的 Cancel 臂（`bot_cmds.rs:1085-1099`）走 `cancel_script`；本轮无 Cancel 返回值留档，属代码路径 + DOM 采样的合并推断」；attempt 2 的 `not_running` / `Config` 标为「该次未直读，`cancel_script(null)` 只在 A 的空闲页直接 eval 过」；`rust/README.md` 同步。
- 低 2（`git diff --stat` 写成三文件）：改为「源码与 `Cargo.toml` 未动；文档改动 `VERIFICATION.md` / `rust/README.md`，`REVIEW.md` 另追加本轮审议记录」。
- NOTE 保留：`MuseDesk pid 23808` 只在启动回显、未落盘留档；`p838_m4_after.out` 采样间隔 12–13 s（写「约每 12 s」可接受）；`DESIGN-video.md` 不改（与 rev57 文档轮惯例一致）；两份文档全文 CRLF、`git diff --check` 退出 0；清理现状与文档一致（无 MuseDesk 进程、`accounts.json` 902 B sha256 `6d7fcd6c4528783c…` 与备份逐字节相同且 active=muse-B、`workspace/projects` 空）。

## rev59：P8.39 >8 MB 预览走 Tauri asset protocol（第四十四轮）审议

独立审议者：general-purpose sub-agent（只读，未改仓库任何文件；留档 `verify-shell/rev59_review.md`）。审议对象：`E:/第二电脑/Muse desk/muse-desk` 工作区未提交 diff（9 文件：`DESIGN-video.md`、`VERIFICATION.md`、`rust/Cargo.lock`、`rust/README.md`、`rust/apps/desktop/Cargo.toml`、`rust/apps/desktop/src/bot_cmds.rs`、`rust/apps/desktop/tauri.conf.json`、`rust/apps/desktop/ui/app.js`、`rust/scripts/ui_smoke.mjs`）；交叉核对留档 `verify-shell/p839_cf.py`、`p839_cf_G1..G7.out`、`*.p839.bak`、`p839_cargo_test.out`、`p839_smoke.out`、`p839_shell.out`、`p839_asset_shell.mjs`、`run_p839_launch.sh`、`p839_accounts.backup.json` 与 `dist/` 实物。

### 审议全文

- 范围：`E:/第二电脑/Muse desk/muse-desk`，分支 `main`，HEAD `d5043aa`；`git status --short` 仅 9 个已声明文件（`M DESIGN-video.md / VERIFICATION.md / rust/Cargo.lock / rust/README.md / rust/apps/desktop/Cargo.toml / src/bot_cmds.rs / tauri.conf.json / ui/app.js / rust/scripts/ui_smoke.mjs`），无未跟踪文件；`git diff --check` 退出 0。
- 证据：`verify-shell/p839_cf.py`、`p839_cf_G1..G7.out`、`*.p839.bak`、`p839_cargo_test.out`、`p839_smoke.out`、`p839_shell.out`、`p839_asset_shell.mjs`、`run_p839_launch.sh`、`p839_accounts.backup.json`、`dist/*`、tauri 2.13.1 源码。全程只读，仅写本文件。

## 发现

| # | 严重度 | 位置 | 发现 | 证据 |
|---|---|---|---|---|
| 1 | 低 | `VERIFICATION.md:2472` | README.txt 末行引文与实物不一致：文档写「（≤ 8 MB 内嵌播放」，实物是「（≤8 MB 内嵌播放」（`≤` 后无空格），且引文截去了末行前半句 | `dist/MuseDesk/README.txt` 末行 repr：`...每条连线可点击删除；mp4 产物点开可在工作台内直接预览（≤8 MB 内嵌播放；更大的文件走 Tauri asset 协议流式加载）。`（文件 2,193 B ✓） |
| 2 | 低 | `VERIFICATION.md:2459` | 命令本体行号标 `bot_cmds.rs:297`，实际 `pub fn project_artifact_media(` 在 `:298`，`:297` 是 `#[tauri::command]` 属性行；同段其余行号引用均准确 | `grep -n`：`298:pub fn project_artifact_media(`；`:275` `fn media_reply`、`:269` `MAX_MEDIA_BYTES`、`:1980`/`:2019` 两个新测试、`bot_cmds.rs:39` `fn workspace`、`app.js:1828` `openVideoArtifact` 逐一命中 |
| 3 | NOTE | `VERIFICATION.md:2476` / `:2480` / `:2483` | 对照组 `restored identical: True` 与 G4/G7 的 `rc 101` 只由 `p839_cf.py` 打到 console，未归档进 `p839_cf_G*.out`（.out 只有 cargo stdout+stderr）；恢复可由现行文件与备份 sha256 全等反证 | 现行文件 sha256 = 备份：`bot_cmds.rs` `eb6b235fe9aa1bf9…`（97,616 B）、`tauri.conf.json` `9d627f15abbadc2f…`（725 B）、`Cargo.toml` `972341e4b10b2955…`（755 B）、`app.js` `7c60ae92bb711ad1…`（82,193 B），`diff -q` 全部相同，与文档所引前缀一致 |
| 4 | NOTE | `VERIFICATION.md:2472` | dist 旧值（exe 8,342,016 / zip 2,661,406 / 2m17s 构建耗时）已被覆盖，无法复核；新值全部可复核 | exe 8,502,272 B sha256 `95117b2b630ff576b9feae99bb86a0ecd24b232953cc070a9cea09f6157974a8`；README 2,193 B；zip 2,721,139 B sha256 `41d03985b801b137dceb29a92eb6947b637915a4055b180032913d2c7936e487`，内含 `MuseDesk/MuseDesk.exe` 8,502,272（内层 sha256 同 exe）+ `MuseDesk/README.txt` 2,193 |
| 5 | NOTE | `VERIFICATION.md:2470` 及缺口节 | 真壳只验到协议层，未验画面解码/播放；文档如实标注，无夸大 | `p839_shell.out`：`readyState:0, networkState:3, videoError:4`；`full{status:200,ct:"video/mp4",len:"13400000",bytes:13400000}`；`range{status:206,cr:"bytes 0-99/13400000",len:"100",bytes:100}`；`outside{status:403,bytes:0}`；`closed{hidden:true,src:null,previewUrl:null}`；net 序列 `bytes=0-`→206 `bytes 0-1023999/13400000`、200、206、403 与文档一致 |

## 核查通过（要点）

- **数字**：`p839_cargo_test.out` 12 组结果 `0/35/28/6/23/13/4/26/13/32/18/13` 与文档一致；desktop 测试数 HEAD 26（16+1+9）→ 28（18+1+9），新测试 `media_preview_switches_to_an_asset_path_above_eight_megabytes`（`:1980`）与 `asset_protocol_config_covers_media_previews`（`:2019`）均绿；`p839_smoke.out` `336 passed, 0 failed, 336 total`，`ok(` 计数 HEAD 331 → 336（+5 条 P8.39 断言）；cargo 输出除 `~/.cargo/config` 弃用提示外无 warning/unused。
- **G1–G7**：G1 1 passed/1 failed（`bot_cmds.rs:2000:68` `unwrap()` on `Err "artifact too large: 8388609 bytes (max 8388608)"`，2000 是 G1 变异后行号，与去 feature 无关）；G2 0/1（`:2032:9` left `$APPDATA/com.musedesk.rust/projects/*/artifacts/*` vs right `$APPDATA/workspace/projects/*/artifacts/*`）；G3 1/1（`:1998:9` `at_cap` 断言）；G4/G7 为 `tauri-build` build script exit code 1（G4 "…or add the `protocol-asset` feature."，G7 "…or remove the `protocol-asset` feature."），断言未跑到；G5/G6 各 `335 passed, 1 failed` 且都红在同一条 `P8.39: the <video> loads through the asset protocol URL and creates no blob URL`，extra 串（`blob:file:///… / blob:file:///…` 与 `file:///C:/Users/smoke/...v-big-1.mp4 / null`）与文档一致；`p839_cf.py` 的 7 处变异与文档描述逐一对应。
- **代码正确性**：`media_reply`（`:275`）边界 `len > MAX_MEDIA_BYTES`（`<=` 走 base64、`== cap` 仍 inline），>8 MiB 分支不调用 `fs::read`（G1/G3 实证测试钉得住上限与边界）；`project_artifact_media`（`:298`）只做 `artifact_path` + `metadata().len()`；`openVideoArtifact` asset 分支先 `revokeObjectURL` 并置 `wb.previewUrl = null` 再 `src = convertFileSrc(...)`，不建 Blob；回退到 base64 分支时按老路径建 Blob；`closePreview` 清 `src`/`pause`/`load`、仅在有 `previewUrl` 时 revoke。测试在行为回退时会红（G1–G3、G5/G6 实测红）；`asset_protocol_config_covers_media_previews` 钉死 `Cargo.toml` 含 `"protocol-asset"`、`enable == true`、scope 精确串。
- **安全/范围**：`tauri.conf.json` `assetProtocol.scope` 恰为 `["$APPDATA/workspace/projects/*/artifacts/*"]`，未加宽；tauri 2.13.1 `src/protocol/asset.rs` 先 `SafePathBuf`（拒 `ParentDir`/`..`）再 `scope.is_allowed`，`scope/fs.rs` `match_options.require_literal_separator: true`（`*` 不跨目录）且 `is_allowed` 先 canonicalize + 解 symlink；真壳 `C:\Windows\win.ini` 403 实证 scope 与 `$APPDATA` 解析（200 命中 `...\com.musedesk.rust\workspace\projects\proj-.../artifacts\v-big-1.mp4`）；`capabilities/default.json` 未加 `asset:default`（tauri 2.13.1 无此权限目录），核心协议不查 capability。
- **真实壳证据自洽**：`p839_shell.out` 的 pid `proj-1a2977ee18b-0` 与 `p839_shell_state.json` 一致；artifact 13,400,000 B（脚本写 12 字节 `ftypisom` 头 + `ftruncate`，与文档一致）；`DevToolsActivePort` = 57023 与文档一致；`run_p839_launch.sh` 在档。
- **残留**：`C:/Users/sfkj/AppData/Roaming/com.musedesk.rust/accounts.json` 902 B sha256 `6d7fcd6c4528783cadea9e14eabb0a62dfe33d31aa86b27096a8967f9093fed9` 与 `verify-shell/p839_accounts.backup.json` 逐字节相同；`.../workspace/projects` 为空目录；`tasklist` 无 MuseDesk 进程。
- **无越界改动**：`DESIGN-video.md` 仅 §4.7（:282）、§10（:366）、§3 命令回包行（:146）与新增 `## 14`（:411）；`rust/README.md` 仅新增 `Forty-fourth pass`；`Cargo.lock` 新增 `http-range 0.1.6` 包块 + `tauri` 依赖一行（`git diff --stat -- rust/Cargo.lock` = 7 行，与文档一致）；`tauri = "2"` 实际版本锁在 2.13.1。

结论：PASS WITH NOTES

### 审议后修复（rev59）

- 低 1（`VERIFICATION.md:2472` README.txt 末行引文与实物不一致）：改为实物全文「每条连线可点击删除；mp4 产物点开可在工作台内直接预览（≤8 MB 内嵌播放；更大的文件走 Tauri asset 协议流式加载）。」（`≤8` 无空格、补回末行前半句）。
- 低 2（`VERIFICATION.md:2459` 命令本体行号）：`bot_cmds.rs:297` → `:298`，并注明 `:297` 是 `#[tauri::command]` 属性行。
- NOTE 保留：`restored identical: True` 与 G4/G7 `rc 101` 只在 console 回显、未归档进 `p839_cf_G*.out`（现行文件与 `.p839.bak` sha256 全等可反证已恢复）；dist 旧值被覆盖无法复核（新值 exe 8,502,272 B / zip 2,721,139 B 已复核）；真壳只验到协议层（`readyState:0` / `videoError:4`）文档已如实标注。

## rev59 M4：P8.39 真站 > 8 MB 成片 asset 协议播放复验（第四十五轮，文档轮）审议

独立审议者：general-purpose sub-agent（只读，未改仓库任何文件；留档 `verify-shell/rev59_m4_review.md`）。审议对象：工作区未提交 diff（`VERIFICATION.md` +36/−1、`rust/README.md` +31；无代码改动）。

范围：`E:/第二电脑/Muse desk/muse-desk`，`main`，HEAD `2a5425e309122c4627313f278e0ca939cf19e0ab`；`git status --porcelain` 仅 `M VERIFICATION.md` / `M rust/README.md`（+36/−1 与 +31），无未跟踪文件，`git diff --check` 退出 0，`rust/Cargo.toml`、`rust/Cargo.lock`、`tauri.conf.json`、`src/app.js` 零改动。只读核验，仅写本文件。

| # | 严重度 | 位置 | 发现 | 证据 |
|---|---|---|---|---|
| 1 | 中 | `VERIFICATION.md:2500`、`:2512`；`rust/README.md:1805`、`:1818` | 时间线把 `lb=false` 记在 **t+112.8 s**，并把归因窗写成「t+100.4 s 到 t+112.8 s 之间 `lb` 由 true 变 false」。留档相反：t+112.8 s 仍 `lb=true`，`lb=false` 首次出现在 **t+116.8 s**，真实翻转窗是 t+112.8→t+116.8 | `p839_real_video.out:56` `07:44:33 t+112.8s state=null attempt=null mdone=false stop=0 lb=true base=4 bubbles=3 ev=11`；`:58` `07:44:37 t+116.8s state=done attempt=1 mdone=true stop=0 lb=false ... ev=15`。修正后窗口落在 `completed 100%`（ev=11）之后的收尾/下载拍，与 `video_download` 尾发 `CloseLightbox` 的代码路径反而更吻合，结论不变，但正文数据与归因区间须改 |
| 2 | 低 | `VERIFICATION.md:2500`；`rust/README.md:1805` | 把 `processing 65%` 归到 **t+108.5 s**。实际 65% 在 t+96.4→t+100.4 之间就已落库（t+100.4 的 `ev=10` 尾三条已是 20% / 60% / 65%），t+108.5 只是仍在 `evTail` 里 | `p839_real_video.out:48` `t+96.4s ... lb=false ... ev=7`；`:50` `t+100.4s ... lb=true ... ev=10`；`:51` evTail `["... processing 20%","... processing 60%","... processing 65%"]`；`p839_real_events.jsonl:8-10` 三条按序落盘。t+100.4 应记「60% 与 65% 均已出现」 |
| 3 | 低 | `VERIFICATION.md:2502`、`:2514`；`rust/README.md:1808`、`:1821` | 成片 sha256 `b2b9b633d0b03ac734b6c9c3…` 与 pid `3500` 无留档来源，无法复核。脚本从不计算 sha（`p839_real_video.mjs` 只 `statSync().size`），`.out`/`.json` 只有 17007472 字节；项目目录已删（`workspace/projects` 空）。pid 3500：`run_p839_real_launch.sh:5` 的 `echo "musedesk_pid=$!"` 是 bash 子壳 pid，本次无 console 留档 | 字节数可核：`p839_real_video.out:62-63` `bytes:17007472` / `17007472`；进程可核：现无 `E:\...\dist\MuseDesk\MuseDesk.exe`，`D:\Program Files\MuseDesk\MuseDesk.exe` 7 个，`CreationDate` 15:34:20–15:34:33，与文档「用户 15:34 起」一致 |
| 4 | 低 | `VERIFICATION.md:2500` | 「（轮询把站点播放器灯箱打开读 player）」写成事实；本轮留档里没有该次 eval 的回显，`p839_real_video.mjs` 的 DOM 采样只读不点，脚本自身不点灯箱。属与 `CloseLightbox` 同类的代码路径推断，后者标了「推断」，此句没标 | `p839_real_video.mjs` `DOM_SAMPLE` 仅 `querySelectorAll` / `!!querySelector('[data-hatch-media-lightbox]')`；`p839_real_video.out:50` 只有 `lb=true`，无 eval 返回 |
| 5 | NOTE | `VERIFICATION.md:2496`；`rust/README.md:1799` | 端口 61685 / 54753 不在任何归档文件（`p839_real_*.out/json`）里，脚本 `argv[2]/argv[3]` 的调用命令行也没留档；但两值仍可从本机 `DevToolsActivePort` 文件直接核到且一致（下一轮启动会被覆盖） | `%LOCALAPPDATA%/com.musedesk.rust/EBWebView/DevToolsActivePort` 首行 `61685`；`%APPDATA%/com.musedesk.rust/accounts/acct-1a28888b5ad-0/EBWebView/DevToolsActivePort` 首行 `54753` |
| 6 | NOTE | `VERIFICATION.md:2502`；`rust/README.md:1808` | 「超过 8 MiB（8,388,608）一倍 / twice the 8 MiB cap」略不精确：17,007,472 / 8,388,608 = 2.03×（「超过一倍」勉强成立）。另预览 `duration: 10`（任务请求 `durationSec 5`）是同性质的站点侧偏差，文档只记了 9:16→16:9 那一条 | `p839_real_video.out:64` `"duration":10`；`p839_real_tasks.json:12` `"durationSec": 5`、`:22` `"durationMs": 0` |
| 7 | NOTE | `VERIFICATION.md:2516` | 句尾「`REVIEW.md` 另追加本轮审议记录」——目前仓库 `REVIEW.md` 无本轮改动（`git status` 仅两个 md）；本轮审议记录先落 `verify-shell/rev59_m4_review.md`，与第四十二/四十四轮句式一致，需后续回填 `REVIEW.md` 才闭环 | `git -C muse-desk status --porcelain` 仅 `M VERIFICATION.md` / `M rust/README.md` |

## 核查通过（要点）

- **留档行数/字段**：`p839_real_video.out` 65 行、`p839_real_events.jsonl` 15 行；`:1` `07:42:40 created: {"pid":"proj-1a2978d777c-0"}`（`createdAt 1797838960508` = 本地 15:42:40.508 ✓）；`:2` `t+4.0s ... stop=1 lb=false base=4 bubbles=3 ev=6`；`:6` `t+12.1s ... stop=0 ... ev=7`；`:48` `t+96.4s ... stop=1`；`:50` `t+100.4s ... lb=true ... ev=10`；`:54` `t+108.5s ... lb=true`；`:58-59` `t+116.8s state=done attempt=1 mdone=true ... ev=15` + 尾三事件 `completed: video-vt-a0a00c87-1.mp4` / `node.completed` / `project.completed`（与 `events.jsonl:13-15` 一致）；`:60` `FINAL state=done error=null mdone=true`。
- **tasks / artifacts / project**：`p839_real_tasks.json` `status completed` / `progress 100` / `remoteId 895ad5fa-395d-4062-8619-9f00f8e472ae` / `file video-vt-a0a00c87-1.mp4` / `width 1280` / `height 720` / `durationMs 0` / `error null` / `warnings []`，`botId bot-1a288fa020f-0`、`accountId acct-1a28888b5ad-0`、`aspect 9:16` 与文档一致；`p839_real_project.json` `timeoutSec 300` / `pollMs 1500` / `busyRetries 3` / `durationSec 5` / `aspect 9:16` 与 `input_text` 提示词一致，`memberBotIds ["bot-1a288fa020f-0"]`；`out:62` `bytes:17007472`。
- **预览段**：`out:64` = `p839_real_state.json:8-32`：`src http://asset.localhost/C%3A%5C...video-vt-a0a00c87-1.mp4`、`readyState 4`、`networkState 1`、`videoWidth 1280`、`videoHeight 720`、`duration 10`、`err null`、`previewUrl null`、`stageAspect "1280 / 720"`、`hidden false`；`played{ok:true,currentTime:2.460048,paused:false,readyState:4}`；`full{status:200,ct:"video/mp4",len:"17007472",bytes:17007472}`；`closed{hidden:true,src:null,previewUrl:null}`（`out:65`）。全部与文档逐项吻合。
- **代码/对照**：`git diff --stat` 只有两个 md，「无代码改动 → 无对照实验」成立（G1–G7 属第四十四轮、`p839_cf.py` 未再动）。
- **round-44 括号注**（`VERIFICATION.md:2487`）：紧跟旧缺口句末，语义通顺（「……再点预览才算闭环（本机也没有 ffmpeg 可造真视频）。（**第四十五轮已补验**：真站成片 17,007,472 B，`videoWidth 1280×720` / `readyState 4` / 静音 `play()` 2.46 s，见第四十五轮。）」），数字与留档一致；仅排版为连续两对括号，不构成误读。
- **残留与 dist**：`accounts.json` 902 B sha256 `6d7fcd6c4528783cadea9e14eabb0a62dfe33d31aa86b27096a8967f9093fed9` 与 `verify-shell/p839_real_accounts.backup.json` 逐字节相同，`settings.activeAccountId` = `acct-1a28888b60a-1`；`workspace/projects` 空（0 项）；`dist/MuseDesk/MuseDesk.exe` 8,502,272 B sha256 `95117b2b630ff576b9feae99bb86a0ecd24b232953cc070a9cea09f6157974a8`（与「第四十四轮 release、本轮未重编」及 README 前缀 `95117b2b630ff576…` 一致）；7 个 `D:\Program Files\MuseDesk\MuseDesk.exe` 进程存活未动。

结论：PASS WITH NOTES

（建议先改 #1 的两处 `lb=false` 时刻与归因窗为 t+112.8→t+116.8 s，并同步 README；#2 顺手把 65% 挪到 t+100.4 拍；#3/#4 补一句「无留档来源/属推断」即可。）

### 审议后修复（rev59 M4）

- 中 1（`lb` 时间线）：`VERIFICATION.md` 第四十五轮时间线改为 t+112.8 s `completed 100%` 且 `lb` 仍为 **true**（`ev=11`）、t+116.8 s 才 `lb=false`（`ev=15`）；归因留白段与缺口 bullet 的翻转窗改为 **t+112.8→t+116.8 s**（`rust/README.md` 同句同改：`t+112.8 s (lb still true) → state=done attempt=1, lb=false at t+116.8 s`）。
- 低 2（65% 时刻）：改为 t+100.4 s `processing 60%` / `65%` 均已出现（`ev=10`），t+108.5 s 记为「`lb=true`（`evTail` 仍列 65%）」；README 同步为 `lb=true with 60% and 65% already logged at t+100.4 s`。
- 低 3（无留档来源）：sha256 `b2b9b633…` 标注「删项目前现场算的，脚本不落 sha、目录已删，无留档可复核（字节数有留档）」；pid 3500 标注「取自现场 `Get-CimInstance Win32_Process` 输出、未落盘留档」；README 同步（`taken ad hoc … not in the archive` / `not archived`）。
- 低 4（灯箱措辞）：t+100.4 s 的 `lb=true` 改成「成因没采 eval 回显，与 `video_download` 轮询读站点 player 的代码路径一致，属推断」；归因留白段两处翻转都标「代码路径 + 两次 DOM 采样的合并推断」。
- NOTE 保留并已落字：端口 61685 / 54753 不在 `p839_real_*` 留档（已注明可从两个 `DevToolsActivePort` 首行核到一致，mjs 命令行未落盘）；倍数改为「约 8 MiB 的 2.03 倍 / 2.03× the 8 MiB cap」并补记站点侧 `duration: 10`（请求 `durationSec 5`）偏差（正文 + 缺口 bullet + README）；`VERIFICATION.md` 句尾改为「本轮独立审议先落 `verify-shell/rev59_m4_review.md`，随后回填 `REVIEW.md`（见本轮『审议后修复（rev59 M4）』）」，本节即为回填。

## rev60：P8.40 `video_download` 重试 sleep 按 deadline 钳制（第四十六轮）审议

独立审议者：general-purpose sub-agent（只读，未改仓库任何文件；留档 `verify-shell/rev60_review.md`）。审议对象：工作区未提交 diff（5 文件：`executor.rs` / `tests/p8_video.rs` / `VERIFICATION.md` / `rust/README.md` / `DESIGN-video.md`）。

范围：HEAD `9e0646f`；`git status --porcelain` → ` M DESIGN-video.md` / ` M VERIFICATION.md` / ` M rust/README.md` / ` M rust/crates/musedesk-runtime/src/executor.rs` / ` M rust/crates/musedesk-runtime/tests/p8_video.rs`（仅 5 个文件，无未跟踪文件）；`git diff --stat` → `5 files changed, 106 insertions(+), 4 deletions(-)`（DESIGN-video.md +6、VERIFICATION.md 28、rust/README.md +20、executor.rs +5/-1、tests/p8_video.rs +50）；`git diff --check` → 退出码 0（无空白错误，仅 core.autocrlf 的 LF→CRLF 提示）；`Cargo.toml` / `Cargo.lock`（含 `apps/desktop/Cargo.toml`）无改动。审查方式：只读静态核 + 留档互核（未复跑 cargo，避免写入 `target/`）。

| # | 严重度（高/中/低/NOTE） | 位置 | 发现 | 证据 |
|---|---|---|---|---|
| 1 | 低 | `DESIGN-video.md:403-405`（§13） | rev60 在 `executor.rs:2308` 处净增 4 行，§13 引用的 5 个位于 2304 行之后的函数行号全部下移 4 行、未同步：§13 写 `fail_video` `executor.rs:2380` → 实际 2384；`video_started` `:2411` → 2415；`cancel_remote_if_started` `:2418` → 2422；`dismiss_video_lightbox` `:2432` → 2436；`video_timeout` `:2444` → 2448（全部 = 现值 −4，正是 rev60 的增行数）。§13 里 2304 行之上的 `:2275` / `:2282`（poll sleep）未漂移，仍准确 | `grep -n "fn fail_video\|fn video_started\|fn cancel_remote_if_started\|fn dismiss_video_lightbox\|fn video_timeout" rust/crates/musedesk-runtime/src/executor.rs` → `2384 / 2415 / 2422 / 2436 / 2448`；`git diff` hunk `@@ -2305,7 +2305,11 @@`（+4 行）。历史记录里的同型引用（如 `VERIFICATION.md:2390` 的 `:2411` / `:2418`）按「当轮快照」可接受，但 §13 是活文档，需 +4 |
| 2 | 低 | `DESIGN-video.md:422`（§15） | 「与 rev58 的 submit busy / poll sleep 用同一个 deadline」把 submit busy 退避钳制归到 rev58；该钳制在 P8.36 rev55 已落地，rev58 只新增了两处 poll sleep 钳制。`VERIFICATION.md:2528` 的写法（「与 submit busy / poll sleep 共用」）没有这个归属错误，仅 §15 有 | `VERIFICATION.md:2260`（「busy 分支 `sleep(min(backoff, remaining))`」在 rev55 表第 3 项）；`verify-shell/rev58_review.md:8`（「submit busy 退避 clamping（`:2155-2175`）上一轮已有」） |
| 3 | NOTE | `rust/crates/musedesk-runtime/tests/p8_video.rs:881-885` | 新测试阈值余量评估：新代码首轮重试会睡满 `remaining`（≈1 s），实测 `elapsed` ≈ 1.0 s，对 `elapsed < 3 s` 余量约 2 s；正常机器/空闲 CI 不可能红，但 debug 构建在极端卡顿（>2 s 调度停顿）下理论上存在偶发红。反向（旧代码误过）余量 7 s（10.05 s 对 3 s），判别性本身无懈可击 | G1 `10.0493839s`（2×5 s + 0.049 s 抖动，说明本机 sleep 精度 ~50 ms）；G2 `8.0471794s`；`rev60_p8_video.out` 全套 19 条 finished in 2.53 s（含本测试 ~1 s）。可接受，若想加余量可把断言改成 `< 2.5 s` 或把 `timeoutSec` 保持 1 即可，不阻塞 |
| 4 | NOTE | `VERIFICATION.md:2538` | 「两轮后恢复并逐字节核对 `restored identical: True`」是 `rev60_cf.py` 的 stdout，未单独落盘；声明本身已由本次独立复核证实（bak 与现行文件 sha256 完整相同），仅缺 transcript | `sha256sum executor.rs.rev60.bak .../executor.rs` → 两者均为 `028d858c20f59e8d1b117a7ea462404547fa7e28d70133ecf66830a0cebdedb4` |
| 5 | NOTE | `VERIFICATION.md:2453 / 2490 / 2524` | 三条历史「仍挂起（未动）」bullet 里仍保留已修项「download 重试 sleep 未钳制（**第四十六轮已修**：按 deadline 钳制）」，「未动」与「已修」字面张力；与仓库既有写法一致（如 `:2453` 的「>8 MB 预览无 asset protocol（第四十四轮已落地）」），不算缺陷，仅提示读感 | `git diff VERIFICATION.md` 三处 `-` / `+` 行；历史同类写法见 `:2453` |

## 核查通过（要点）

**1. 代码改动正确性（executor.rs:2304-2314）**
- `deadline` 定义在 `run_video`（`executor.rs:2023` 起，止于 `:2378`）的 `:2122`：`let deadline = Instant::now() + Duration::from_secs(cfg.timeout_sec);`，submit 循环（`:2139` / `:2155`）、poll 循环（`:2240` / `:2275` / `:2282`）与 download 重试分支（`:2311`）用的是同一个变量，中间无 shadow（`grep -n "deadline" executor.rs` 仅 2122/2139/2155/2240/2275/2282/2311 七处，全为同一 fn 作用域；`Instant` 是 `Copy`，不涉 move）。
- `remaining = deadline.saturating_duration_since(Instant::now())` 在预算已过时返回 `Duration::ZERO`；`Duration::from_millis(5000).min(ZERO) = ZERO`，`std::thread::sleep(ZERO)` 立即返回 → 立即重试。不会 panic（`saturating_*` 不 panic）。
- 无热转：download 重试受 `dl_left` 约束（`:2290` `let mut dl_left = crate::video::DOWNLOAD_RETRIES;`，`video.rs:44` `DOWNLOAD_RETRIES: u32 = 2`），`sleep(0)` 后最多再循环 2 次必落到 `Ok(Bytes)` / `Err(e) => fail_video`（`:2315`）。
- 语义未变：diff 只替换 `std::thread::sleep(Duration::from_millis(cfg.poll_ms));` 一行并加 3 行注释；`dl_left -= 1`、`warnings.push(format!("download failed: {} (retry)", e.message()))`、重试计数、非 `Io` 错误直落 `fail_video` 均未动（`git diff` executor.rs 段）。
- 无裸 sleep 残留：`grep -n "sleep(" rust/crates/musedesk-runtime/src/executor.rs` 仅 4 处真实调用 —— `:2175`（`backoff.min(remaining)`）、`:2276`、`:2283`、`:2312`（均 `cfg.poll_ms.min(remaining)`），另 `:2310` 是注释里的「`sleep(poll_ms)`」。全部钳制。
- 正常构建无编译 warning（`grep warning: verify-shell/rev60_p8_video.out verify-shell/rev60_cargo_ws.out` 除 cargo `config` deprecation 外为空；G2 里的 `unused variable: remaining` 只在 G2 变异体中出现，属预期）。

**2. 新测试的鉴别力（tests/p8_video.rs:851-899）**
- 流程实测推演（对照 mock 源码）：`MockVideoDriver::submit` 回 `Processing` + `remote-1`（`video.rs:408-417`）；`VideoRunner::snap` 只 `push_poll` 一次（`p8_video.rs:194-199`），`MockVideoDriver::poll` 在 `q.len()==1` 时克隆队首（`video.rs:419-430`）→ 首次 poll 即 `Completed`；`absorb_video` 把它推进终态，`if !task.status.is_terminal()`（`executor.rs:2281`）为假 → **poll 阶段一次也不睡**，循环顶 `:2196` 直接 break。因此进入 download 时 `deadline` 剩余 ≈ 1 s（`timeoutSec=1`，`MIN_VIDEO_TIMEOUT_SEC = 1`，`video.rs:32` 合法；`pollMs=5000` 在 `1..=60_000` 内）。`timeoutSec=1` 与 download 自洽：download 分支本轮没有 deadline 检查，只有 sleep 钳制——第一次重试睡 `min(5000ms, ≈1s)` = ≈1 s（把预算耗尽），第二次重试 `remaining = 0` → `sleep(0)`，第三次 `Ok`，`elapsed ≈ 1.0 s < 3 s`；`timeoutSec` 到点不会中断 download（符合设计，不改语义）。
- 失败注入顺序正确：`download_fail` 的队列在 `VideoRunner::video` 的 Download 臂先于 driver 消费（`p8_video.rs:258-264`），故 3 次下载依次为 `Err(Io)` / `Err(Io)` / `Ok(fake_mp4)`，`runner.count("download") == 3`、warnings 2 条 `download failed`。
- 旧代码必然红：裸 `sleep(5000ms)` ×2 = 10.0 s > 3 s（G1 实测 `10.0493839s`，panic 在 `p8_video.rs:882:5`）。新代码必然绿（≈1.0 s）。G2（固定 4 s 上限）4+4 = 8 s 仍红（实测 `8.0471794s`）→ 断言区分的是「按 deadline 的 remaining 钳制」，不是「换一个更小的常量」。flaky 仅剩「新代码侧 >2 s 调度停顿」一种理论风险（见发现 3）。

**3. 留档与行号一致性**
- `verify-shell/rev60_cargo_ws.out`：12 组计数逐行 `0 / 35 / 28 / 6 / 23 / 13 / 4 / 26 / 13 / 32 / 19 / 13`（行 11/52/86/98/127/146/156/188/207/245/270/289，doc-tests 两个 0 在行 295/301），行 264 `test video_generate_download_retry_sleep_is_clamped_by_the_deadline ... ok`，行 303 `rc=0`。与 doc `0/35/28/6/23/13/4/26/13/32/19/13`、rc=0 逐项吻合。
- `verify-shell/rev60_p8_video.out`：行 23 新测试 `ok`，`test result: ok. 19 passed; 0 failed; ... finished in 2.53s`；与 doc「19 passed」一致。
- `verify-shell/rev60_cf_G1.out`：`10.0493839s`、`panicked at crates\musedesk-runtime\tests\p8_video.rs:882:5`、`18 filtered out`、`# rc=101`、`finished in 10.07s`；与 `VERIFICATION.md:2539` / `rust/README.md` 逐字吻合。
- `verify-shell/rev60_cf_G2.out`：`8.0471794s`、同 panic 位置、`# rc=101`、`finished in 8.06s`；与 `VERIFICATION.md:2540`「8.0471794s（… finished in 8.06s）」吻合。
- 备份：`verify-shell/executor.rs.rev60.bak` 与工作区 `rust/crates/musedesk-runtime/src/executor.rs` 的 sha256 完整相同 = `028d858c20f59e8d1b117a7ea462404547fa7e28d70133ecf66830a0cebdedb4`，doc 引用的前缀 `028d858c20f59e8d…` 正确，且现行文件未被对照实验残留改动（逐字节一致）。
- 时间戳链一致：bak 16:02 → G1 16:03 → G2 16:04 → p8_video 16:06 → cargo_ws 16:13。
- 行号引用：`executor.rs:2308-2312` = 注释 2308-2310 + `remaining` 2311 + `sleep` 2312（`nl -ba` 实测）；doc 中「原为 `executor.rs:2308`」指 HEAD 版本裸 sleep，HEAD 版本该行确为 `std::thread::sleep(Duration::from_millis(cfg.poll_ms));`（diff `-` 行）；`tests/p8_video.rs:852` = `fn video_generate_download_retry_sleep_is_clamped_by_the_deadline()`（`#[test]` 在 851）；`p8_video.rs:882:5` = `assert!` 宏列 5。全部命中。
- 数量声明：HEAD `git show HEAD:rust/crates/musedesk-runtime/tests/p8_video.rs | grep -c "#\[test\]"` = 18，工作区 = 19 → 「`p8_video` 18 → 19」属实；`p8_video` 19 与两份 .out 吻合。

**4. 文档措辞**
- 引用来源属实：`verify-shell/rev58_review.md:42` 原文「**download 的重试 sleep 仍未按 deadline 钳制**（`executor.rs:2308`，`Io` 重试时 `sleep(poll_ms)`）」，`VERIFICATION.md:2528` 引号内逐字一致（rev58 审议把它记为「顺手提一下，不算新问题」，本轮按 NOTE 补掉，无夸大）。
- 数字均有留档支撑且核对无误：120 s = `2 × MAX_VIDEO_POLL_MS`（`video.rs:36` `60_000`）✓；120 s 超时属 desktop `video_download` 本轮未动 ✓（`VERIFICATION.md:2217`）；「第四十五轮真站跑里没触发 download Io 重试”有 `VERIFICATION.md:2501` `warnings:[]` 佐证 ✓；「真站没再跑」明写为未验证，未把推测写成实测 ✓（第四十六轮段只引 G1/G2 留档数值与单测，不含真站实测声称）。
- DESIGN §13 与 §15 无冲突：§13 说的是 poll 循环两处 sleep（`executor.rs:2275` / `:2282`，均在本轮插入点 2304 之上、行号未漂移），§15 说的是 download 重试分支 sleep（`2308-2312`），互补两类路径。唯一瑕疵是 §13 的 5 个下游函数行号漂移（发现 1）与 §15 的 rev58 归属（发现 2）。

**5. 越界改动**
- `git status --porcelain` 仅 5 个文件，与任务声明的允许集合同构；无 `Cargo.toml` / `Cargo.lock` 改动；`git diff --check` 退出 0；无新文件、无删除。

修复建议：把 `DESIGN-video.md:403-405`（§13）的 5 个 executor 行号各 +4（`2384` / `2415` / `2422` / `2436` / `2448`），并把 §15 的「rev58 的 submit busy」改成「已有的 submit busy（P8.36 rev55）/ rev58 的 poll sleep」；其余无需改。

结论：PASS WITH NOTES

### 审议后修复（rev60）

- 低 1（`DESIGN-video.md` §13 行号漂移）：rev60 在 `executor.rs:2308` 净增 4 行，§13 引用的 5 个下游函数行号各 +4 改正：`fail_video` `:2380`→`:2384`、`video_started` `:2411`→`:2415`、`cancel_remote_if_started` `:2418`→`:2422`、`dismiss_video_lightbox` `:2432`→`:2436`、`video_timeout` `:2444`→`:2448`（已 `grep -n "fn fail_video|fn video_started|fn cancel_remote_if_started|fn dismiss_video_lightbox|fn video_timeout"` 核对）。
- 低 2（`DESIGN-video.md` §15 归属）：改为「与已有的 submit busy（P8.36 rev55）/ rev58 的 poll sleep 用同一个 deadline」。
- NOTE 保留：新测试新代码侧 elapsed ≈ 1.0 s 对 3 s 阈值余量约 2 s（旧代码 10.05 s / G2 8.05 s 判别无问题）；`restored identical: True` 为脚本 stdout 未落盘，但本次独立复核 bak 与现行 `executor.rs` sha256 同为 `028d858c20f59e8d1b117a7ea462404547fa7e28d70133ecf66830a0cebdedb4`；三条历史「仍挂起」bullet 保留已修项并括注「第四十六轮已修」，与仓库既有写法一致。

## rev60 M4：P8.40 真站 `video_generate` 复验（第四十七轮，文档轮）审议

独立审议者：general-purpose sub-agent（只读，未改仓库任何文件；留档 `verify-shell/rev60_m4_review.md`）。审议对象：工作区未提交 diff（`VERIFICATION.md` +34/−1、`rust/README.md` +31；无代码改动）。

**范围**
- HEAD：`f377957576baba753283fc6ccf4af32ba281477c`（`2026-12-21 16:17:29 +0800`，「P8.40: clamp the video download retry sleep to the generation deadline (rev60)」）
- `git status --porcelain`：`M VERIFICATION.md`、`M rust/README.md`（仅两个 md，无 `Cargo.toml` / `Cargo.lock` / 源码改动）
- `git diff --stat`：`VERIFICATION.md | 34 +++++++++++++++++++++++++++++++++-`、`rust/README.md | 31 +++++++++++++++++++++++++++++++`，`2 files changed, 64 insertions(+), 1 deletion(-)`
- `git diff --check`：无输出，rc=0（干净）
- 只读审查：未改动仓库任何文件；除本报告外未写任何文件

| # | 严重度（高/中/低/NOTE） | 位置 | 发现 | 证据 |
|---|---|---|---|---|
| 1 | NOTE | `VERIFICATION.md:2552` | 「main CDP 端口 64630、muse-A 窗 51076（`DevToolsActivePort` 首行；未另行留档命令行）」——端口可从磁盘现存的 `DevToolsActivePort` 首行复核，与文档一致（mtime 16:25:22 / 16:25:24，与 16:25:21 起壳吻合）；「未留档命令行」自注成立（`run_p840_real_launch.sh` 无端口，脚本取 `process.argv[2]/[3]`） | `%LOCALAPPDATA%\com.musedesk.rust\EBWebView\DevToolsActivePort` = `64630\n/devtools/browser/2a54cf8b-…`；`%APPDATA%\com.musedesk.rust\accounts\acct-1a28888b5ad-0\EBWebView\DevToolsActivePort` = `51076\n/devtools/browser/317a53b4-…` |
| 2 | 低 | `VERIFICATION.md:2568`、`rust/README.md:1875-1876` | 被杀 PID `22764`/`16:25:21` 无落盘留档（只有现场 `Get-CimInstance` 输出；文档未标注「未落盘」，第四十五轮同类信息是明确自注的）。旁证齐全：现无 `E:\*` 的 MuseDesk.exe 进程，`D:\Program Files\MuseDesk\MuseDesk.exe` 恰 5 个进程、CreationDate 15:34:20–15:34:22（与「用户 15:34 起」一致，未被误杀），且 16:25:21 起壳与两份 `DevToolsActivePort` mtime 一致 | `Get-CimInstance Win32_Process -Filter "Name='MuseDesk.exe'"` → 仅 5 行 `D:\Program Files\MuseDesk\MuseDesk.exe`（pid 7416/2120/13388/13236/2936，15:34:20–22） |
| 3 | NOTE | `VERIFICATION.md:2552`（引 `p840_probe.out`） | 探针第 1 行 `"active":null` 未引但存在：探针读 `s.settings.activeAccountId`，而 `get_state` 的键在顶层（`keys:["accounts","activeAccountId","hibernated","maxActiveAccounts"]`），故恒为 null——探针写法问题，不是 accounts.json 未改。文档未据此下结论，`activeAccountId=acct-1a28888b5ad-0` 的事实由 `tasks.json` 的 `accountId`/`botId` 佐证 | `p840_probe.out:1` 全文；`p840_real_video.out:59` `"accountId":"acct-1a28888b5ad-0","botId":"bot-1a288fa020f-0"` |
| 4 | NOTE | `VERIFICATION.md:2561` | 「等 `loadedmetadata` 最多 20 s」措辞与脚本略偏：脚本没有监听 `loadedmetadata`，而是轮询 `readyState>=1 && videoWidth>0`（上限 20 s）。结果 `readyState:4 / videoWidth:1280` 不受影响 | `p840_real_video.mjs:133` `while (Date.now() - t0 < 20000 && !(v.readyState >= 1 && v.videoWidth > 0)) await sleep(200);` |
| 5 | 低 | `VERIFICATION.md:2558`、`rust/README.md:1866-1868` | sha256 这次确实落盘（`p840_real_state.json:33`），但成片已随测试项目删除（`workspace/projects` 现为空），该 sha 事后**无法再复核**；文档措辞克制（只说「脚本内算 + 落 state json / 补第四十五轮 sha 无留档来源那条」），未把它们说成可复核——可接受，但读者容易把「有留档」当「可复核」 | `p840_real_state.json:33`；`os.listdir(%APPDATA%\com.musedesk.rust\workspace\projects)` → `[]` |
| 6 | NOTE | `p840_real_video.out:59`（文档引 `tasks.json` 未提） | `tasks.json` 的 `createdAt`/`updatedAt`/`completedAt` 三值相同，全等于 `1797841554421`（08:25:54.421Z，即建项目时刻），而任务实际 t+112.4 s（08:27:46）才 completed、artifact `modifiedMs 1797841664424`（08:27:44.424Z）——时间戳字段没随状态推进刷新。属观察，文档未引用这三字段，本轮结论不受影响 | `p840_real_video.out:59` vs `:60`；`createdAt 1797841554421` = 2026-12-21 08:25:54.421 UTC |
| 7 | 低 | `VERIFICATION.md:2545` | 第四十六轮缺口 bullet 末尾括注通顺、指向明确（「第四十七轮已补验：…；那次下载仍是一次成功，Io 重试分支本身仍只有单测 + 对照实验」），但前句以「。」收尾后再接粗体括注，句读略生硬；信息本身没夸大成「已覆盖 Io 重试」 | `git diff` 该行；`VERIFICATION.md:2545` 全文 |
| 8 | NOTE | `VERIFICATION.md:2556` / `:2559` / `:2576` | 本轮没有重复第四十五轮的「`lb` false→true 成因未采 eval 回显、属推断」注记，但正文只列 `stop=1 / lb=true / bubbles=4 / lb=false` 数值，未对 `lb` 翻转做任何成因归因；`video_eval_raw` 抢焦点也没写成实测 → 不构成「把推断写实测」。「站点侧进度 40%→20%」判为站点侧，取自 `evTail` 里站点脚本抓的 `processing NN%` 文本（非站点 API 直读），措辞已限「记录备查，不是应用缺陷」 | `p840_real_video.out:48-49` `stop=1 … ev=8` + evTail 末条 `processing 20%`；`:50-51` `lb=true bubbles=4 ev=10`；`:56-57` `lb=false ev=15` |
| 9 | 低 | `VERIFICATION.md:2556`、`rust/README.md:1862` | t+100.4 s 那行 `p840_real_video.out:50` 是 `stop=0`（t+96.3 s 的 `stop=1` 已回落），文档只写了 `lb=true bubbles=4` + 60%/65%，省略了 `stop` 的回落（省略非错，时间线未失真） | `p840_real_video.out:48` `stop=1` → `:50` `stop=0 lb=true bubbles=4` |
| 10 | NOTE | `VERIFICATION.md:2550`、`rust/README.md:1852` | 文档写 `dist/MuseDesk/MuseDesk.exe`，实为**仓库外** `E:/第二电脑/Muse desk/dist/MuseDesk/MuseDesk.exe`（沿用第四十二～四十六轮写法，收尾行 `:2568` 写了完整路径）。现场复核：8,502,784 B、sha256 `f04a3d20e0807c6b0e2a0d8e3773963163d7784a0820476bd0142c349b7d683f`、mtime 16:21（HEAD 提交 16:17:29 之后 → 与「P8.40 重建的 release」吻合） | 文件属性 + `hashlib.sha256` 实测；`git log -1 f377957 --date=iso` |

## 核查通过（要点）

**1. 时间线 / 数字与留档逐条对齐（全部命中 `p840_real_video.out`，64 行，`wc -l` = 64）**

| 文档 | 留档 |
|---|---|
| 08:25:54（UTC）建项目 | `:1` `08:25:54 created: {"pid":"proj-1a297b50be8-0"}`；`tasks.json` `createdAt 1797841554421` → 实算 `2026-12-21 08:25:54.421Z` ✓（脚本用 `toISOString().slice(11,19)`，确为 UTC，标注「（UTC）」正确；本地钟 16:25:54 与 `DevToolsActivePort` mtime 16:25:22 一致） |
| t+4.0 s `node.dispatched` / `vt-1cdc79c8 submitted (5s, 9:16)` / `processing 20%`、`stop=1 base=3 bubbles=3 ev=6` | `:2` `t+4.0s … stop=1 lb=false base=3 bubbles=3 ev=6`；`:3` evTail 三条逐字 ✓ |
| t+12.1 s `stop=0` | `:6` `t+12.1s … stop=0 … ev=6` ✓ |
| t+16.1 s `processing 40%`（`ev=7`） | `:8` `ev=7`；`:9` 末条 `processing 40%` ✓ |
| t+96.3 s `stop=1`（`ev=8`，evTail 末条 `processing 20%`，40%→20% 回退） | `:48` `t+96.3s … stop=1 … ev=8`；`:49` 尾三条 `20% / 40% / 20%` ✓ |
| t+100.4 s `lb=true bubbles=4`、60% / 65%（`ev=10`） | `:50` `t+100.4s … lb=true base=3 bubbles=4 ev=10`；`:51` 末两条 `60% / 65%` ✓ |
| t+112.4 s `state=done attempt=1 mdone=true`（`ev=15`，`lb=false`）、尾事件 completed / node.completed / project.completed | `:56` `t+112.4s state=done attempt=1 mdone=true stop=0 lb=false base=3 bubbles=4 ev=15`；`:57` 三条逐字 ✓；`:58` `FINAL state=done error=null mdone=true` ✓ |
| `tasks.json`：`completed` / `progress:100` / `remoteId 6f761b71-bdae-4477-9ecc-6a53dd7cdd61` / `url blob:https://muse.ai/24cb5734-…` / `file video-vt-1cdc79c8-1.mp4` / `width:1280 height:720 durationMs:0 error:null warnings:[]` | `:59` 逐字段吻合（完整 url `blob:https://muse.ai/24cb5734-49b0-4147-9ccd-0471a1fcef76`，文档用 `…` 截断）✓ |
| `project_artifacts` `[{name:…, bytes:15542731}]`；磁盘 15,542,731 B；脚本内 sha256 `a4c83b9a…a07b`（落 `p840_real_state.json`） | `:60`、`:61`、`:62`；`p840_real_state.json:6` `bytes 15542731`、`:33` `sha256 "a4c83b9ab74528c45795bc1cb7838753d17dcd53fd3602707f8e335de9f1a07b"` ✓（state json 里**有** sha，文档「落 p840_real_state.json」成立） |
| `> 8 MiB（≈ 1.85 倍）` | 15542731 / 8388608 = **1.85284** ✓（README 写 `1.85x`，同） |
| 预览 `src` = `http://asset.localhost/C%3A%5C…%5Cvideo-vt-1cdc79c8-1.mp4`、`readyState:4`、`networkState:1`、`videoWidth:1280`、`videoHeight:720`、`duration:10`、`err:null`、`previewUrl:null`、`stageAspect:"1280 / 720"`、`hidden:false` | `:63` meta 字段逐一吻合（百分号编码串逐字符比对一致）✓；`state.json:8-20` 同 |
| 静音 `play()` 2.5 s：`ok:true`、`currentTime:2.460064`、`paused:false`、`readyState:4` | `:63` played ✓（脚本 `currentTime=0`→`play()`→`sleep(2500)` 再读，`p840_real_video.mjs:144-148`） |
| `fetch(src)`：200、`content-type: video/mp4`、`content-length: 15542731`、实读 15,542,731 字节 | `:63` full `{"status":200,"ct":"video/mp4","len":"15542731","bytes":15542731}` ✓ |
| 关预览：`hidden:true`、`<video>` 的 `src` 属性 `null`、`wb.previewUrl` 仍 `null` | `:64` `closed: {"hidden":true,"src":null,"previewUrl":null}`；脚本 `:166` 取 `v.getAttribute("src")`，文档写「`src` 属性」措辞准确 ✓ |
| 环境引用：`accounts ["acct-1a28888b5ad-0:muse-A:on","acct-1a28888b60a-1:muse-B:on"]`、页 `https://muse.ai/`、`聊天 — wendy`、`ta=1 stop=0 lb=false bubbles=3 ready=complete` | `p840_probe.out:1-2` 逐字吻合 ✓ |
| 项目配置：`input_text` 提示词、bot `bot-1a288fa020f-0`、`durationSec 5`、`aspect 9:16`、`timeoutSec 300`、`pollMs 1500`、`busyRetries 3` | `p840_real_video.mjs:36-46` 配置逐项吻合 ✓（提示词文本与 `:59` `prompt` 一致） |

**2. 「推断 vs 实测」**
- rev60 的 download Io 重试钳制分支**本轮未触发**，文档三处明写且互相一致：`VERIFICATION.md:2557`「（`warnings` 空 → 下载一次成功，rev60 的 Io 重试分支本轮没被真站触发）」、`:2575`「**仍未被真站触发**（本轮 `warnings: []`、下载一次成功）—— 只有 `p8_video` 单测 + G1 / G2 对照；要真站触发得构造 CDN 下载失败，未做」、`rust/README.md:1873-1875`「clamped download-retry branch itself was not triggered … rests on the unit test + counterfactual only」。没有把 rev60 改动写成「真站已验」。
- `stop=1` / `lb=true` / `lb=false` 只作数值记录，未写成因；未出现「eval 回显」类实测声称（上一轮 `VERIFICATION.md:2500` 的「成因没采 eval 回显、属推断」本轮正文未越界）。
- 结论句克制：「rev60 的改动没有破坏真站链路」（`:2574`），未升级为「rev60 已真站验证」。
- 「08:25:54（UTC）」「站点侧观察（记录备查，不是应用缺陷）」两处限定与留档一致。

**3. 可复核项**
- exe：`E:/第二电脑/Muse desk/dist/MuseDesk/MuseDesk.exe` 实测 **8,502,784 B**、sha256 `f04a3d20e0807c6b0e2a0d8e3773963163d7784a0820476bd0142c349b7d683f`，文档前缀 `f04a3d20e0807c6b…`（`VERIFICATION.md:2550`/`:2545`）与 README `f04a3d20e0807c6b...`（`:1853`）均正确；mtime 16:21 晚于 HEAD 16:17:29，与「P8.40 重建」自洽。
- 端口 64630 / 51076：见上表 #1，从现存两份 `DevToolsActivePort` 首行核实一致。
- `p840_probe.out` 两行全文与文档引文一致（仅未引 `"active":null`，见 #3）。
- `p840_real_accounts.backup.json`：**902 B**，sha256 `6d7fcd6c4528783cadea9e14eabb0a62dfe33d31aa86b27096a8967f9093fed9`，文档 `6d7fcd6c4528783c…` ✓；且与当前 `accounts.json` **逐字节相同**（`a==b True`）。
- `run_p840_real_launch.sh`：确为 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--remote-debugging-port=0 --no-sandbox"` + 起 `E:/第二电脑/Muse desk/dist/MuseDesk/MuseDesk.exe` + `sleep 900`（与「按 P8.37 配方起壳」「保活任务停」一致；文档所说的「删三处旧 `DevToolsActivePort`」不在脚本内，属起壳前手工步骤，两份文档表述一致）。
- `p840_real_video.mjs` 与文档描述流程一致：`create_project`→`project_start`→4 s 采样循环（`:88` `sleep(4000)`）→`ev.slice(-3)`（`:70`）→ `project_artifacts` → 脚本内 sha（`:118`）→ `selectProject`+`openArtifact`→20 s 等元数据（`:133`）→ 静音播放 2.5 s（`:144-148`）→ `fetch` → `closePreview`（`:166`）。

**4. 残留清理**
- `%APPDATA%\com.musedesk.rust\accounts.json`：现 **902 B**，sha256 `6d7fcd6c4528783cadea9e14eabb0a62dfe33d31aa86b27096a8967f9093fed9`，与备份逐字节相同；`settings.activeAccountId` = `acct-1a28888b60a-1`（muse-B）✓，账号两个 `acct-1a28888b5ad-0`(muse-A) / `acct-1a28888b60a-1`(muse-B) 均在。
- `%APPDATA%\com.musedesk.rust\workspace\projects`：目录存在、内容 `[]`（测试项目已删）✓。
- 进程：`Get-CimInstance Win32_Process -Filter "Name='MuseDesk.exe'"` 只读查看 → 仅 5 个 `D:\Program Files\MuseDesk\MuseDesk.exe`（pid 7416 / 2120 / 13388 / 13236 / 2936，CreationDate 2026-12-21 15:34:20–15:34:22），**无** `E:\...\dist\MuseDesk\MuseDesk.exe` 残留在跑；原 Electron 版未被触碰 ✓（与文档「5 个进程、用户 15:34 起、未动」逐项吻合）。

**5. 文档措辞 / 结构**
- 结构：第四十七轮段落在 `VERIFICATION.md:2548-2570`，随后新增 `### 未验证 / 已知缺口（P8.40 M4 复验后）`（`:2572-2578`，5 条）；与前几轮「轮次段 + 缺口段」顺序一致；第四十六轮缺口 bullet 括注（`:2545`）通顺、未夸大（见 #7）。
- `rust/README.md` 的 `Forty-seventh pass`（`:1851-1880`）：与中文段数字/措辞逐项一致——8,502,784 B、sha 前缀、902 B 备份 sha 前缀、64630/51076、`p840_probe.out` 的 `ta=1 stop=0 lb=false bubbles=3`、**64 lines**、`proj-1a297b50be8-0`、`vt-1cdc79c8`、t+4.0/12.1/16.1/96.3/100.4/112.4 s、`ev=6/7/8/10/15`、`stop=1 base=3 bubbles=3`、`lb=true bubbles=4` 60%/65%、`lb=false`、`remoteId 6f761b71-…`、`url blob:https://muse.ai/24cb5734-...`、`width 1280 height 720`、`warnings []`、15,542,731 B（1.85x 8 MiB）、sha256 全串、预览 5 项、播放 `currentTime 2.460064`、fetch 200 `video/mp4` 15542731、关预览 `src` 清空 / `previewUrl` 仍 null、pid 22764 / 16:25:21、5 个 Electron 进程 15:34 未动、还原 sha 与 `acct-1a28888b60a-1`、项目已删、未重跑 cargo / smoke——无数字冲突，无超出中文段的额外断言（仅缺 `ready=complete` / `networkState 1` / `hidden:false` / `assetPath` 等次要项，属裁剪）。
- `git diff --check` 干净（rc=0）；`git status --porcelain` 只有两个 md → `Cargo.toml` / `Cargo.lock` / 源码零改动成立；「无代码改动 → 无对照实验」「本轮未重跑 cargo / smoke」与仓库状态自洽（`VERIFICATION.md:2570`）。
- `VERIFICATION.md:2570` 声称「本轮独立审议先落 `verify-shell/rev60_m4_review.md`，随后回填 `REVIEW.md`」——`REVIEW.md` 存在（859,414 B，末段 `### 审议后修复（rev60）` 属第四十六轮），回填路径可落。

结论：PASS WITH NOTES

修复建议（可选，均在留档/措辞层面，不影响本轮结论）：把 `VERIFICATION.md:2561` 的「等 `loadedmetadata` 最多 20 s」改成「轮询到 `readyState>=1 && videoWidth>0` 最多 20 s」，并在 `:2568` 顺带注明 pid `22764` 系取自现场 `Get-CimInstance` 输出、未另存留档（与第四十五轮 `:2514` 的自注写法对齐）。

### 审议后修复（rev60 M4）

- 低 1（`VERIFICATION.md` 第四十七轮收尾段 / `rust/README.md` `Forty-seventh pass`）：pid 22764 补注「取自现场 `Get-CimInstance Win32_Process` 输出、未落盘留档」（README 同步 `from the live Get-CimInstance output, not archived`）。
- 低 2（`VERIFICATION.md` 预览段）：`等 loadedmetadata 最多 20 s` 改为 `轮询到 readyState>=1 && videoWidth>0 最多 20 s`（与 `p840_real_video.mjs:133` 实际循环一致）。
- NOTE 保留：端口 64630 / 51076 可复核（两个 `DevToolsActivePort` 首行，mtime 16:25:22 / 16:25:24），命令行未落盘已自注；`p840_probe.out` 首行 `"active":null` 是探针读 `s.settings.activeAccountId` 而 `get_state` 把该键放在顶层的探针口径问题（active 由 `tasks.json` 的 `accountId` 佐证）；成片 sha 落 `p840_real_state.json` 但文件已随项目删除、事后不可复核（文档未称可复核）；`tasks.json` 的 `createdAt/updatedAt/completedAt` 同为 `1797841554421`（未刷新，文档未引）；第四十六轮缺口 bullet 末尾括注句读略生硬但指向明确；第四十七轮时间线只记 `stop/lb/bubbles` 数值、未做成因归因。

## rev61：P8.41 firstFrame / refImages 接站点脚本（script v4）审议

# rev61 审议：P8.41 firstFrame / refImages 接站点脚本（script v4）
范围说明：只读审议。读了 `git diff`（video_site.rs / bot_cmds.rs / VERIFICATION.md / rust/README.md）、`video_site.rs` 全文、`bot_cmds.rs` 相关函数、`musedesk-runtime` 的 `VideoError/retryable/ref_images_from` 与 `executor.rs` 输入装配、`store.rs` 的 `read_artifact_bytes`；跑了 `grep`/`sed`/`sha256sum`/`wc`/`git show HEAD`/`git status`；核对了 `verify-shell/` 下 `rev61_*`、`p841_probe*.out`、`p842_real_*`、`dist/` 实物与 `AppData/com.musedesk.rust/accounts.json`、`workspace/projects`；未修改任何仓库文件。

| # | 严重度 | 位置 | 发现 | 证据 |
|---|---|---|---|---|
| 1 | 高 | `rust/apps/desktop/src/video_site.rs:373`（`attach_state_script`） | 附件就绪判定用全文档 `document.querySelector('img[alt="' + names[i] + '"]')`，不限定 composer。发送后线程里用户消息带的同名 `img[alt]` 长期留在 DOM 里，所以同一账号第二次提交（任务重试复用同名产物、或别的项目有同名产物）时，即使 composer 一张也没挂上，`ready` 也会立刻为 `true` 并直接 `submit_script` 发送——新功能「确认缩略图出现才发送」的保证在非首跑失效；同名残留也绕过失败分支 | `p842_real_ref.out:8–12`（发送前 alts 两张、rm=2）与 `:13–77`（t+4.0 s 直至 t+112.4 s 都是 `rm=0 alts=["p842_frame.png","p842_ref.png"]`，即线程里同 alt 图长期存在）；代码 `video_site.rs:372–374` |
| 2 | 中 | `rust/apps/desktop/src/video_site.rs:194–198`（`resolve_one`） | `&raw[..raw.len().min(64)]` 对 `&str` 按字节切片：无逗号的 `data:` 串只要第 64 字节落在多字节 UTF-8 字符内部就直接 panic（byte index is not a char boundary）。例：`"data:" + "a"*58 + "画…"`（`画` 占字节 63..66，索引 64 非边界）。输入来自 `input_text` 节点 → `refImages`/`firstFrame` 字符串，普通项目图输入即可触发，没有任何 `get(..)`/`chars()` 保护 | `video_site.rs:195–198`；`executor.rs:2096`（`ref_images_from` 原样字符串进 `VideoSubmit`） |
| 3 | 中 | `rust/apps/desktop/src/bot_cmds.rs:1225–1228`（`video_submit`）、`rust/apps/desktop/src/video_site.rs:90–121`（`submit_script`） | `refs` 为空时不调 `clear_leftovers`，`submit_script` 也不检查 composer 是否还挂着 `移除附件`；而 attach 失败路径不清残留（`bot_cmds.rs:1294` 只在 `attempt == 0` 清）。上一轮两次尝试超时后 composer 里已挂上的缩略图会留下，下一次无 ref 的提交把旧附件静默随 prompt 发到站点 | `bot_cmds.rs:1225` `if !refs.is_empty() { attach_ref_images(...)? }`；`bot_cmds.rs:1294–1296`；`video_site.rs:95–115` 只查 textarea/stop/send，不查 `移除附件` |
| 4 | 低 | `rust/apps/desktop/src/bot_cmds.rs:1249–1266`（`clear_leftovers`） | 固定最多 8 拍、8 拍后不再确认是否清空就返回 `Ok(())`。残留 >8 个时第二次 `attach_script` 命中 `left` 守卫返回 `{error:"io"}` → `VideoError::Io`（可重试），不是文档叙述的「清掉→再 attach→仍缺→siteChanged」，且可重试会在这里反复空转 | `video_site.rs:335–336`（`left` → `io`）；`bot_cmds.rs:1250–1265` 循环后无校验 |
| 5 | 低 | `rust/apps/desktop/src/video_site.rs:914–916`（`rev61_resolve_ref_images_rejects_bad_or_oversized_input`） | `..\escape.png` 的断言消息写「a traversal path is a config error」，实际只是 `std::fs::read` 读不到该相对路径 → `Config`；`resolve_one` 路径分支本就允许任意本地路径、不做穿越校验，这条断言没钉住它声称的行为（若 cwd 上级恰好有 `escape.png`，测试会读成功而变红） | `video_site.rs:222–236`（路径分支无任何限制）；`video_site.rs:914–916` |
| 6 | 低 | `rust/apps/desktop/src/video_site.rs:767–848`（4 条 rev61 单测） | 新增 6 条里 4 条是对生成 JS 文本 / `include_str!("bot_cmds.rs")` 源码的子串与下标断言，不是行为测试；G1/G2 只证明「删调用」「只放第一张」两种改法会红，`s.contains("i < items.length")`、`s.contains("dt.items.add(new File([bytes]")` 对等价错误实现不敏感；`:837` 的断言依赖 8 空格+换行的源码字面排版，rustfmt 一改就红；12 MiB 合计上限、`unique_ref_name` 的 `k` 回退分支没有行为断言 | `video_site.rs:773–795`、`830–847`；`rev61_cf_G1.out` / `rev61_cf_G2.out` 仅覆盖两种变异 |
| 7 | 低 | `VERIFICATION.md:2607` | zip sha256 前缀写错：docs 说 `9bb7a77b8e8530fc…`，实际 `dist/MuseDesk-0.1.0-win-x64.zip` = `9bb7a77b8e853e0fc402a64ec07fdb982e178da5793bfb570a9f635688f1afb8`（第 13–16 位 `30fc` 应为 `3e0f`）。大小 2,733,132 B 与 zip 内 `MuseDesk/MuseDesk.exe` 8,526,848 + `MuseDesk/README.txt` 2,696 对得上 | `sha256sum` 实物；`unzip -l` 条目 |
| 8 | NOTE | 留档 | 无法从留档复核的声称：① `pid 114584`、CDP 端口 `59367` / `61280` 只出现在文档编辑脚本 `verify-shell/edit_verif_rev61.py`，无原始输出落盘（`p842_real_ref.mjs:13–14` 端口取自 argv，`run_p842_real_launch.sh` 用 `--remote-debugging-port=0`）；② `*.rev61.bak` 两个备份文件已不在盘上、`restored identical vs: True bc: True` 未落盘（只能间接核对：当前文件 sha 前缀 `9522cb61f9a18e78` / `fd5fa2d36319dd16` 与 docs 给的备份 sha 一致）；③ 「解析后的 `out: ["p842_ref.png"]` 在 state.json 里可见」：`p842_real_state.json` 与 `p842_real_ref.out` 无该字段，项目已删；④ G1/G2 的 `rc 101`、`rev61_cargo_ws.out` 的 `rc=0` 不在落盘文件里（G1/G2 末尾仅有 `error: test failed`，ws 只有 `test result: ok` 行）；⑤ 「首次构建 2 条 never used 警告」只有最终 `rev61_build.log`（1m30s / exit=0 / 仅 cargo config 弃用 warning），首次构建无日志 | 各留档文件 + `grep -rn "59367\|61280\|114584" verify-shell/` 只命中 `edit_verif_rev61.py` |
| 9 | NOTE | `p842_real_ref.out:6–12`、`p842_real_ref.mjs:110–137` | 「Rust 侧先确认缩略图再 submit」是从 DOM 轨迹推断：`sawSend` 由脚本按 `alts=[] && stop=1` 推出，留档没有 `attach_state_script` / `attach_script` 的 Rust 侧返回值日志；docs 用词也是「脚本据此判」，标注了推断属性，但严格证据只有 DOM 时序 | `p842_real_ref.mjs:110–137`；`VERIFICATION.md:2612` |

## 核查通过（要点）

- 行号与行数全部对得上：`video_site.rs` 547→1019 行，`SITE_SCRIPT_VERSION:48`、`FILE_INPUT_SELECTOR:54`、`REMOVE_ATTACHMENT_SELECTOR:55`、`MAX_REF_IMAGE_BYTES:59`、`MAX_REF_TOTAL_BYTES:60`、`REF_ATTACH_TIMEOUT_MS:63`、`REF_ATTACH_POLL_MS:64`、`RefImage:126`、`image_mime_of:132`、`safe_ref_name:149`、`unique_ref_name:164`、`resolve_one:187`、`resolve_ref_images:253`、`clear_attachment_script:301`、`attach_script:316`、`attach_state_script:366`；`bot_cmds.rs` 2039→2144 行，`VideoAction::Submit:1087`、`video_eval_with:1165`、`video_account:1192`、`video_submit:1211`、`attach_ref_images:1241`。
- 测试数字：HEAD `video_site::tests` 9 → 当前 15（新增 6 条），desktop 测试 28 → 34；`rev61_cargo_ws.out` 的非 doc `test result` 序列 `0/35/34/6/23/13/4/26/13/32/19/13` 全 ok；`rev61_smoke.out` 336 passed / 0 failed；`rev61_cf_baseline.out` 15 passed，G1/G2 均 14 passed / 1 failed。
- `resolve_ref_images` 顺序（`firstFrame` 先、`refImages` 后）、空值/空文件/不支持扩展名/读不到/单张 >6 MiB/合计 >12 MiB → `VideoError::Config`（`retryable()` 仅 Busy/Timeout/Io 为真）、`safe_ref_name` 字符集与 `unique_ref_name` 去重（`ref.png`/`ref-2.png`）与文档一致；三条新脚本返回的 `{error:"siteChanged"|"busy"|"io"}` 经 `task_from` 映射到对应错误类，同步 IIFE 无 async/await。
- 锁与顺序：`video_submit` 先 resolve（不持锁）→ 读 account → 拿 per-account turn lock → `block_on` 内 activate → ensure_video_page → 条件 attach → submit_script；`video_account` 抽取与原 `video_eval_with` 行为等价（先锁 state 读账号、释放后再锁 turn），poll / cancel / close_lightbox / download 分支未改；`ensure_video_page` 已有 `tokio::time::sleep` 先例，attach 轮询同一上下文。
- 版本 3→4 无漏改：全仓 grep 只剩 `rust/crates/musedesk-runtime/tests/p8_video.rs:702` 的测试文案 `"(script v3)"`（fixture 错误消息，不是版本断言）及 `video_site.rs:252/823` 注释里的 v3 历史说明；旧测试 `rev58_probe_and_cancel_report_the_truth` 钉 3→4 与 `:48` 一致，其余脚本经 `ver = SITE_SCRIPT_VERSION` 自动跟随。
- 文档数字（除 #7）：`rev61_build.log` 1m30s / exit=0、无 dead_code 警告；exe 8,526,848 B sha `777ad76654b26a2aab1d91294340a7fb3c90c63e28474e1019159192c2e9fefc` 逐字符匹配；`README.txt` 2,696 B、UTF-8 BOM + 全 CRLF、末行文案与 docs 所引一致、sha 前缀 `79ed8f6b62e6bbad` 匹配；`p841_probe*.out` 支持隐藏多选 input / 附加文件按钮 / 117×88 blob 缩略图 / 移除附件 / change 后 `input.files[0]` 丢失 / 1500·3000·5000 ms 三拍。
- 真站留档一致：`p842_real_ref.out` 76 行；t+112 ms `firstSeen`（frame, rm=2）、t+259 ms `seenBothAt`（4 个 alt, rm=2）、t+1158 ms `alts=[] stop=1`、t+2242 ms 起稳定两张，t+4.0 s（ev=13，20/40%）、t+100.4 s（stop=1, ev=14，40→20%）、t+104.4 s（lb=true, ev=16，60/65%）、t+112.4 s（state=done attempt=1 mdone=true ev=21，node.artifact 路径）；`tasks.json` 字段（5 s / 9:16、remoteId `5bbe3be2…`、url `blob:https://muse.ai/5fdec38c…`、file、1280×720、durationMs 0、warnings []）；artifact 15,190,592 B、sha `85176dc34bf73c8d…`、预览 meta/played/full/closed 全字段与 docs 一致；`p842_frame.png` 2,273 B sha 前缀 `ff14baa207539a5e`、`p842_ref.png` 4,801 B 前缀 `2e6cb8d063f7ee3c` 实物可复核；`accounts.json` 现 sha `6d7fcd6c4528783c…`、active `acct-1a28888b60a-1`、`workspace/projects` 为空，与收尾声称一致。
- 缺口段诚实且与留档吻合：成片内容是否按参考图生成未验、失败分支未真站构造、路径/data URL 分支仅单测、12 MiB 未真站压（真站仅 7,074 B）、`threadBlobImg=0`、旧缺口未动，均如实列出；`p842_real_ref.out` 的 `thrBlobImg=0` 与 `t+259 ms` 4 个 alt（`maxAlts 4`）也在缺口里点名。
- 工作区只改了 4 个文件（`git status` 无未跟踪残留、无 `.rev61.bak` 留在仓库），对照实验脚本已删备份。

结论：REVISIONS_REQUIRED

### 审议后修复（rev61）

第一轮审议结论 REVISIONS_REQUIRED 后按条修复（细节与行号见 `VERIFICATION.md` 的「审议后修复（rev61，第四十八轮）」段）：

- **高 1（`attach_state_script` 全文档 `img[alt]`）→ 已修**：`COMPOSER_ROOT_SELECTOR`（`video_site.rs:57` = `[data-hatch-composer-chrome="true"]`）内的根查询；`attach_state_script`（`:384`）用 `root.querySelector('img[alt="<name>"]')` + `leftovers: root.querySelectorAll('button[aria-label="移除附件"]').length`，根缺失 → `siteChanged`「composer root not found」；`clear_attachment_script`（`:307`）与 `attach_script`（`:328`）也只在根内找移除按钮 / 查残留。真站证据：`p843_real_ref.out` 里 t+371 ms 根内两张缩略图 + `rrm=2`（`nRoot=1`）→ 发送，t+1145 ms 起线程里 `alts` 2–4 个但 `ralts=[] rrm=0`。
- **中 1（`&raw[..min(64)]` 按字节切 panic）→ 已修**：`resolve_one`（`video_site.rs:200`）改 `raw.chars().take(64).collect()`；单测加 `data:` + 58×`a` + `画` + `tail` 断言 `Config`；G4 变异（改回字节切）实测 panic `end byte index 64 is not a char boundary; it is inside '画' (bytes 63..66)`。
- **中 2（无 refs 不清 composer / attach 终失败不清残留）→ 已修**：`video_submit`（`bot_cmds.rs:1216`）改成 `if refs.is_empty() { clear_composer_leftovers(&win).await?; } else { attach_ref_images(&win, &refs).await?; }`；`attach_ref_images`（`:1296`）两次尝试失败后都调 `clear_composer_leftovers`（清不掉时把清空错误与缺图说明合并报 `SiteChanged`）；就绪再加 `leftovers == names.len()` 条件，失败说明由 `attach_failure_detail`（`:1366`）生成。G1 / G5 变异分别证明「丢 attach 调用」「改回旧 `if !refs.is_empty()`」都会变红。
- **低 1（`clear_leftovers` 8 拍后不校验）→ 已修**：`clear_composer_leftovers`（`bot_cmds.rs:1249`）`CLEAR_TICKS = 24` 拍，最后一拍后再读一次确认 `left == 0`；仍不清 → `SiteChanged("the composer still holds attachment(s) after 24 remove clicks …")`；`stop` 在挂时（`status:"busy"`）直接放行给 `submit_script` 报 busy。
- **低 2（`..\escape.png` 断言不钉行为）→ 已修**：改成确定性的 `dir/no-such-dir/escape.png` + 断言消息含 `cannot read ref image`（写明路径分支就是直接读文件系统、不做穿越限制）。
- **低 3（4 条源码文本断言）→ 部分修**：新增行为断言 `rev61_unique_ref_name_numbers_duplicates_and_keeps_the_extension`（`video_site.rs:984`）、12 MiB 合计上限与多字节截断两条行为断言；`rev61_submit_runs_the_attach_step_before_the_send_script`（`:871`）去掉了 8 空格源码字面量，改为 `find` 偏移 + 结构子串 + `clear_composer_leftovers(win).await` 出现次数 == 2。DOM 脚本无法在单测里执行，JS 文本断言性质仍在（已知限制，写进缺口）。
- **低 4（zip sha 前缀笔误）→ 已修**：`VERIFICATION.md` 第 48 轮段就地改成 `9bb7a77b8e853e0f…`（旧 zip 实测），并在修复段注明。
- **NOTE**：无法复核的当轮现场声称（pid 114584 / 端口 59367 / 61280 / `out: ["p842_ref.png"]`）已在缺口段点名；本段新跑的 pid 121764 / 端口 53649 / 53868 同样注明是现场读取、未另存。
- **重测**：`video_site::tests` 16（desktop 35）；workspace `0/35/35/6/23/13/4/26/13/32/19/13` rc=0；`ui_smoke` 336 passed；对照 G1–G5 全红 + 恢复逐字节一致（`rev61_cf_run.out`）；release 重建 2m 10s（`rev61_build.log`）；dist 更新（exe 8,559,104 B sha `95eaf7ae…`、README.txt 2,780 B sha `118aa7ae…`、zip 2,744,680 B sha `bc4370e9…`）；修复后新 dist 真站复验 `proj-1a297e4d1b2-0` / `vt-3beed80b` 成片 16,451,229 B（`p843_real_ref.out` 82 行）。


## rev61 rev2：增量复审（PASS WITH NOTES）

独立只读增量复审（sub-agent `agent-8d8391f7-c984-437d-a476-3128ae11d053`；全文落档 `verify-shell/rev61_review2.md`，下方同文）。修复前一轮的高 1 / 中 1 / 中 2 / 低 1 / 低 2 / 低 4 复核通过，新提 3 条低 + 2 条低（文档）+ 3 条 NOTE。

# rev61 增量复审（修复后）：P8.41 `firstFrame` / `refImages` 接站点脚本（script v4）

范围说明：只读复审，未修改任何文件。核对了 `git status --porcelain` / `git diff` / `git diff --check`（干净，rc=0；`REVIEW.md`、`VERIFICATION.md`、`rust/README.md`、`video_site.rs`、`bot_cmds.rs` 共 5 个已改文件，无未跟踪、无 `*.rev61.bak` 残留；题述「4 个文件」不含被本轮回填的 `REVIEW.md`）；读了 `video_site.rs` 全文（1159 行）、`bot_cmds.rs` 附件路径全文（2220 行）、`theater_cmds.rs::eval_value`、`store.rs::read_artifact_bytes`、`task_from`；实测了 `dist/` 三件套、zip 内条目、`rev61_cargo_ws.out` / `rev61_smoke.out` / `rev61_build.log` / `rev61_cf_*.out` / `rev61_cf_run.out` / `rev61_cf.py` / `p843_real_ref.out` / `p843_real_state.json` / `p843_real_ref.mjs` / `p843_real_accounts.backup.json` 与 `%APPDATA%/com.musedesk.rust/accounts.json`、`workspace/projects`；未跑 cargo / node / 未起壳。

| # | 严重度 | 位置 | 发现 | 证据 |
|---|---|---|---|---|
| 1 | 低 | `video_site.rs:313-314`（`clear_attachment_script`） | composer 根缺失时返回 `{status:"clear", removed:false, left:0}`，被 `clear_composer_leftovers` 当作「已清空」放行；而 `attach_script`（`:347-348`）与 `attach_state_script`（`:387-389`）同一条件报 `siteChanged`「composer root not found」。无 refs 路径下 `submit_script` 不查 composer 根，若站点改名该属性，遗留附件不清且照常发送——正是中 2 要堵的失效模式在站点 DOM 变动下的残留口子；单测也未钉根缺失行为 | `video_site.rs:313-314` vs `:347-348`、`:387-389`；`bot_cmds.rs:1277-1280`；`rev61_clear_attachment_script_clicks_one_remove_button`（`:855-868`）只断言查根与一次点击 |
| 2 | 低 | `bot_cmds.rs:1278-1285`（`clear_composer_leftovers` 收尾读） | 24 拍后的复查若恰好还有 1 个按钮，脚本会点掉它并返回 `removed:true, left:0`，但判定写成 `removed != Some(true) && left == 0`，于是报 `SiteChanged("… still holds attachment(s) after 24 remove clicks (left=0 …)")`：报错文案自相矛盾（刚清空却称仍残留）。安全上偏保守（仍报错），但超过 24 个附件的场景错误信息误导，且点完即返错未再确认 | `bot_cmds.rs:1271-1285`；`video_site.rs:317-319`（`left: btns.length - 1`） |
| 3 | 低 | `video_site.rs:345-348`（`attach_script`） | 文件输入仍用全文档 `document.querySelector('input[type="file"]')`，且在查 composer 根之前；另两个脚本已改为根内查询。若页面别处（弹层 / 侧栏）先挂了 `input[type=file]`，`DataTransfer` 会落到错误输入；本次真站 `nRoot=1` 未暴露 | `video_site.rs:345-348`；`p843_real_state.json` `nRoot:1` |
| 4 | 低 | `VERIFICATION.md:2589-2594`（第 48 轮段行号） | 修复段声明「取代」的只有 exe / README / zip 哈希、测试计数、对照失败行号与真站记录，**不含**第 48 轮段的源码行号，而这些行号已整体后移 4–55 行：`RefImage:126→130`、`image_mime_of:132→136`、`safe_ref_name:149→153`、`unique_ref_name:164→168`、`resolve_one:187→191`、`resolve_ref_images:253→256`、`clear_attachment_script:301→307`、`attach_script:316→328`、`attach_state_script:366→384`、`video_submit:1211→1216`、`attach_ref_images:1241→1296`（修复段只顺带写了 307/328/384/1216/1296） | `grep -n` 实测当前行号；`VERIFICATION.md:2633` 取代清单 |
| 5 | 低 | `dist/MuseDesk/README.txt` 末段、`rust/README.md:1882` | 文案写「单张 ≤ 6 MB、合计 ≤ 12 MB」，代码上限是 6 / 12 **MiB**（6,291,456 / 12,582,912）；略超 6 MB（如 6.2 MB）的图会被拒，与文案的「≤ 6 MB」不符 | `video_site.rs:66-67`；README 文本实测（2,780 B，BOM+CRLF，23 行） |
| 6 | NOTE | `VERIFICATION.md:2644/2664` | 两处 `rc=0` 声称只存在于文档：`rev61_smoke.out` 只有 `336 passed, 0 failed, 336 total`，`rev61_cargo_ws.out` 只有各 `test result: ok` 行，均无进程码落盘（对照实验的 rc 在 `rev61_cf_run.out` 有） | 两文件 `grep -i rc` 无命中；`rev61_cf_run.out:2/20/39/58/77/96` 有 `rc=` |
| 7 | NOTE | `bot_cmds.rs:1312/1319`、`:1274` | 两个小口子：① `task_from(&v,"attach")?` / `task_from(&st,"attach_state")?` 提前 `?` 返回时跳过本次清残留（`{error:"io"}` 时残留留到下次 submit 的清场来兜，可重试类会重入；根缺失则本来就清不了）；② clear 的 `busy` 放行依赖紧接着 `submit_script` 再查一次 stop 按钮，若 stop 在这两次 eval 之间卸载（毫秒级窗口），无 refs 提交会在未清场的情况下发送 | `bot_cmds.rs:1309-1319`、`:1274-1276`；`video_site.rs:95-97` |
| 8 | NOTE | `VERIFICATION.md:2662`、`rust/README.md:1882` | `p843` 的 `sawSend:false` 被解释为「采样粒度」；同一条轨迹也等价支持「两张图从 composer 原子搬到线程、全程 `alts` 从未为 0」（t+371 ms `ralts` 两张、t+1145 ms `alts` 两张 `ralts=[]`），两种解读未区分；文档已自标推断，不算误导 | `p843_real_ref.out:5-17`；`p843_real_state.json` `att` |

### 核查通过要点（逐条核对修复）

- **高 1（全文档 `img[alt]`）→ 到位**：`COMPOSER_ROOT_SELECTOR`（`video_site.rs:57` = `[data-hatch-composer-chrome="true"]`）；`attach_state_script:384` 用 `root.querySelector('img[alt="' + names[i] + '"]')` + `leftovers: root.querySelectorAll('button[aria-label="移除附件"]').length`，根缺失 → `{error:"siteChanged", message:"composer root not found (script v…)"}`；`clear_attachment_script:307`、`attach_script:328` 同根内查询；`{rm}` 注入为单引号 JS 串包双引号属性选择器，语法正确；三脚本全同步（测试断言无 `async`/`await`）；`attach_state` 的 `error` 经 `task_from`（`video_site.rs:549-568`）映射为 `VideoError::SiteChanged`（非重试），在 `attach_ref_images:1319` 直接上抛。G3 变异（回退 `document.querySelector`）红 @ `:831:9`。真站佐证：t+371 ms `ralts` 两张 `rrm=2` `nRoot=1`，t+1145 ms 起 `alts` 2/4 个而 `ralts=[] rrm=0`。
- **中 1（字节切 panic）→ 到位**：`video_site.rs:200` `raw.chars().take(64).collect()`；单测 `data:`+58×`a`+`画`+`tail` 断言 `Config`；G4 变异回到 `&raw[..min(64)]` 实测 panic `video_site.rs:202:21 end byte index 64 is not a char boundary; it is inside '画' (bytes 63..66)`。
- **中 2（无 refs / 失败不清 composer）→ 到位**：`video_submit:1216` `if refs.is_empty() { clear_composer_leftovers(&win).await?; } else { attach_ref_images(&win, &refs).await?; }`（`:1230-1235`）；`attach_ref_images:1296` 进循环前清一次、每次尝试失败后清一次（`matches("clear_composer_leftovers(win).await").count()==2`），清不掉时把清空错误与 `attach_failure_detail` 合并报 `SiteChanged`（`:1349-1354`，文案会重复一个 `(script v4)`，仅观感）；就绪条件 `ready==true && left == names.len()`（`:1322`），`names` 经 `safe_ref_name`+`unique_ref_name` 去重且字符集 `[A-Za-z0-9._-]`，按 alt 逐个计数不误判；`attach_failure_detail:1366` 两支（缺图点名 / 数量不符）与调用处一致。G1 红 @ `:886:14`、G5 红 @ `:895:9`。
- **低 1（清场不校验）→ 到位**：`clear_composer_leftovers:1249` `CLEAR_TICKS=24`、每拍一、点 150 ms、收尾再读一次；`status:"busy"` 放行正确（`stop` 挂着时不动 composer，由 `submit_script` 的 `[data-hatch-composer-action="stop"]` 分支报 `busy`）；仍不清 → `SiteChanged`（非重试），不再借 `Io` 空转。残留见上表 #2。
- **低 2（`..\escape.png` 断言）→ 到位**：改成确定性缺失路径 `dir/no-such-dir/escape.png`，断言 `Config` + `cannot read ref image`（并写明路径分支直接读文件系统、无穿越限制）；另加多字节截断、单张 6 MiB+1、合计 12 MiB（6+6 过、+6 拒）行为断言。
- **低 3（源码文本断言）→ 部分修，且已如实标注**：新增行为断言 `rev61_unique_ref_name_numbers_duplicates_and_keeps_the_extension`（`:984`，`ref-2`/`ref-3` 跳占名、`noname-2`）；`rev61_submit_runs_the_attach_step_before_the_send_script`（`:871`）改为定位源码片段后的偏移 + 结构子串 + 出现次数（G1/G5 可区分，反过来断言删除/移位也会红）；仍留 JS 文本断言与两处空白敏感的反向源码断言（`"\n            clear_composer_leftovers"`、`"\n                let raw = video_eval("`），rustfmt 改动后只会弱化不会误红。DOM 脚本无法在单测里跑属已知限制，文档写明。
- **低 4（zip sha 笔误）→ 到位**：`VERIFICATION.md` 第 48 轮段旧 zip 已就地改为 `9bb7a77b8e853e0f…`（实测旧逻辑一致）；`9bb7a77b8e8530fc` 仅剩修复段说明与 `REVIEW.md` 首轮发现行。
- **行号 / 行数全部复核一致**：`video_site.rs` 1159、`bot_cmds.rs` 2220；`video_site.rs:57/200/307/328/384/801/831/871/886/895/984/1009` 与 `bot_cmds.rs:1216/1230/1249/1296/1366` 逐行命中（`:200` 为 `chars().take(64)`、`:1230` 为 `if refs.is_empty() {`、`:1366` 为 `attach_failure_detail`）。
- **测试与留档**：`#[test]` 计数 16（`video_site.rs`），`rev61_cf_baseline.out` 16 passed / 19 filtered；`rev61_cargo_ws.out` 309 行、序列 `0/35/35/6/23/13/4/26/13/32/19/13` 全 ok；`rev61_smoke.out` 336 passed / 0 failed；`rev61_cf_run.out` 含 `rc=0/101` 六处、`restored identical vs: True bc: True`、`final sha vs: 96d9998acdfa209a bc: 06caa0a331aea03c`，与当前两文件 sha 前 16 位实测一致；无 `*.rev61.bak` 残留。
- **对照实验**：`rev61_cf.py` 五个变异与实际报错行一一对应（G1 `:886:14`、G2 `:801:9`、G3 `:831:9`、G4 `:202:21`、G5 `:895:9`，各 15 passed / 1 failed，rc=101），每轮后回写原文；G5 锚点正是 `G1_OLD → if !refs.is_empty()`，与文档描述一致。
- **dist 三件套**：exe 8,559,104 B / README 2,780 B / zip 2,744,680 B 的 sha256 与文档逐字符一致；zip 两条目 `MuseDesk/MuseDesk.exe` 8,559,104、`MuseDesk/README.txt` 2,780，解压字节与散装文件 sha 全等；README 为 UTF-8 BOM + 全 CRLF（23 行），末段文案与文档所引一致（MB/MiB 见 #5）；`rev61_build.log` 6 行，`Finished … in 2m 10s`、`exit=0 elapsed=131s`，仅 cargo config 弃用警告。
- **真站复验留档**：`p843_real_ref.out` 82 行（`.console.log` 与它 sha 相同 `ef7d617c…`），关键行：t+1 ms `alts=[] ralts=[] nRoot=1 stop=0`；`attachment evidence` 的 `firstSeen/rootFirstSeen/rootBothAt` ms=371、`rm=2`、`rrm=2`、`maxAlts 4`、`maxRootAlts 2`、`maxRootRm 2`、`nRoot 1`、`sawSend:false`；t+1145 ms 起 `alts` 2/4 个 `ralts=[] rrm=0 stop=1`；t+108.4 s `stop=1 ev=14`、t+112.4 s `lb=true ev=16`、t+116.4 s `state=done attempt=1 mdone=true ev=21`，事件尾 `node.artifact …video-vt-3beed80b-1.mp4`；`tasks.json` 字段（`4b3c…` 同款：`completed/100/remoteId f261b186…/url blob:https://muse.ai/603dd787…/video-vt-3beed80b-1.mp4/1280x720/durationMs 0/error null/warnings []`）与文档一致；`p843_real_state.json` 1,804 B 的 `att` / `meta` / `played`（`currentTime 2.466686`）/ `full`（200 `video/mp4` 16,451,229）/ `sha256 615526cc…` / `closed` 与文档一致；`p842_frame.png` 2,273 B、`p842_ref.png` 4,801 B 实物在。`p843_real_ref.mjs` 的 `ralts/rrm/nRoot` 查询与 `attach_state_script` 同选择器（`[data-hatch-composer-chrome="true"]`、`button[aria-label="移除附件"]`、`img[alt^="p842_"]`）。
- **收尾状态**：备份与当前 `accounts.json` 均 902 B、sha `6d7fcd6c4528783c…`、字节全等，`settings.activeAccountId = acct-1a28888b60a-1`（muse-B），`workspace/projects` 为空。
- **文档自洽**：第 48 轮段的旧 exe/README/zip 哈希、测试计数、对照失败行号、真站记录均被修复段明确列入「取代」；（源码行号遗漏见 #4）；`rust/README.md` 与 `VERIFICATION.md` 的测试计数（16 / 35、workspace 序列、336）、exe sha 前缀、成片 16,451,229 B、`proj-1a297e4d1b2-0` / `vt-3beed80b`、t+0.37 s / t+1.15 s 一致（README「4 document-wide」为 t+4.5 s 起的形态，属简写）；旧 NOTE（pid / 端口 / `out: ["p842_ref.png"]` 不可复核）已在修复段与缺口段点名，处理诚实。

### 结论

**PASS WITH NOTES**

高 1 / 中 1 / 中 2 / 低 1 / 低 2 / 低 4 均已在代码与重测中真正落地并经变异实验钉住；低 3 按「部分修 + 如实披露」处理；无新引入的高 / 中级缺陷。遗留为 5 条低（#1 清场脚本根缺失与另两脚本口径不一、#2 25 张附件的收尾报错文案自相矛盾、#3 `attach_script` 文件输入仍全文档查、#4 第 48 轮段源码行号过期且未列入取代、#5 MB/MiB 文案）与 3 条 NOTE，均不影响本修复的正确性与可复核性。

增量复审对象：rev61 修复（高 1 / 中 1 / 中 2 / 低 1 / 低 2 / 低 3 / 低 4）

[Agent ID: agent-8d8391f7-c984-437d-a476-3128ae11d053]

### 审议后修复（rev61 rev2）

逐条处置（详见 `VERIFICATION.md`「复审后修复（rev61 rev2，第四十八轮）」）：
- **低 #1（`clear_attachment_script` 根缺失读成已清空）→ 已修**：根缺失返回 `{error:"siteChanged", message:"composer root not found (script v4)"}`（与 `attach_script` / `attach_state_script` 一致）；单测加断言并禁止旧的 `status:"clear"` 分支。
- **低 #2（`clear_composer_leftovers` 收尾读自相矛盾）→ 已修**：删掉循环后的第二次收尾读，循环内读 `left`：已空（`removed:false,left:0`）立即 `Ok`；点了一下（`removed:true`）睡 150 ms 后 `left==0` → `Ok`；仍不清 → `SiteChanged`。
- **低 #3（`attach_script` 文件输入全文档查）→ 已修**：改为取根之后 `root.querySelector('input[type="file"]')`；单测加断言。
- **自查时序补丁**：点掉最后一个附件的点击后也睡 150 ms（让 React 提交）再返回，避免紧接着的 `attach_script` `left` 守卫 / `submit_script` 读到未卸载的按钮；单测加断言。
- **低 #4（第 48 轮段行号漂移）→ 已修**：rev2 段给出终态行号表并声明取代前两段的全部源码行号。
- **低 #5（MB / MiB）→ 已修**：命中仅在 `dist/MuseDesk/README.txt`（`rust/README.md` 本来写 MiB），改为 `6 MiB（6,291,456 字节）/ 12 MiB（12,582,912 字节）` 并写明「输入框根内」。
- **NOTE #6**：本轮 `rev61_cargo_ws.out` / `rev61_smoke.out` 末尾落盘 `rc=0`。**NOTE #7**：两个毫秒级窗口未改，如实保留。**NOTE #8**：新真站跑 `sawSend: true`。
- **重测与对照**：`video_site` 16 passed；workspace `0/35/35/6/23/13/4/26/13/32/19/13` rc=0；`ui_smoke` 336 rc=0；G1–G5 全红（`89a59956018efaa7` / `328f1676577f494d` 逐字节恢复）；release 2m 08s exit=0；dist 重建（exe 8,560,640 B sha `e0a86264…`、README.txt 2,845 B sha `57996938…`、zip 2,741,621 B sha `943f11e2…`）；rev2 真站复验 `proj-1a297fddb56-0` / `vt-60383a74` 成片 17,893,514 B sha `ed1c3573…`（`sawSend: true`，根内 t+222 ms 起两张缩略图 + `rrm=2`，发送后根内空）。


## rev62：P8.42 `video_compose` 真 ffmpeg 实跑验证（第四十九轮，测试轮）审议

# P8.42 rev62（第四十九轮，`video_compose` 真 ffmpeg 实跑）独立审议

结论：**PASS WITH NOTES**

---

## 核查通过（要点）

以下各点均由本人阅读文件或执行命令核对，未依赖摘要。

1. **改动范围**（`git status --porcelain -uall` / `git diff --name-only`）：仅 `VERIFICATION.md`、`rust/README.md`、`rust/crates/musedesk-runtime/tests/p8_video.rs` 三处；`crates/musedesk-runtime/src/*` 与 `apps/desktop/*` 零改动。`video.rs` sha256 = `48156f40bef1ccbba1b5695f7f5a6f891ba6f9e869002941e7199037dbfc449f`、`executor.rs` = `028d858c20f59e8d1b117a7ea462404547fa7e28d70133ecf66830a0cebdedb4`，与文档、`rev62_cf_run.out` 首行一致。dist 三件实测：`dist/MuseDesk/MuseDesk.exe` 8,560,640 B `e0a862645de4ce8c…`、`README.txt` 2,845 B `57996938e813b70a…`、`MuseDesk-0.1.0-win-x64.zip` 2,741,621 B `943f11e2381cc193…`，与文档一致；「生产代码零改动 → dist 不重建」成立。
2. **diff 形态**：`p8_video.rs` 仅在文件末尾追加（hunk `@@ -1202,3 +1202,327 @@`，+324 行），HEAD 版本 `wc -l` = 1204，当前 1528，`#[test]` 计数从 19 增至 20；未改动其余测试。新增 4 个辅助函数 `real_cmd` / `real_content_box` / `real_compose_run` / `done_output` 与 1 条测试。
3. **环境变量未设时零副作用**（`tests/p8_video.rs:1314-1317`）：`std::env::var("MUSEDESK_TEST_FFMPEG")` 失败即 `eprintln!` + `return`，在 `temp_dir`、`is_file()`、任何 `Command` 之前；全文件无 `set_var`/`remove_var`。`rev62_p8v_noenv.out:8` 有 `skipped: MUSEDESK_TEST_FFMPEG is not set`，20 passed；`rev62_cargo_ws.out:256/278` 因无 `--nocapture` 不打印该行但耗时 2.53 s，同样跳过。测试不读/写全局状态，无隐式顺序依赖。
4. **环境变量设了之后的失败形态**：`ffmpeg` 不是文件直接断言（`:1319`），同目录无 `ffprobe(.exe)` 直接断言（`:1321-1326`），不会静默跳过；实际路径含中文与空格（`E:/第二电脑/Muse desk/...`）能正常工作（`rev62_p8v_real.out`）。
5. **图形构造与 `executor.rs` 行为一致**：
   - `InputText`（`executor.rs:568-581`）输出 `{"out": text}`，text 为 `serde_json::to_string(clips)` 即 `["clipA.mp4","clipB.mp4"]`；
   - `Transform`（`executor.rs:742-760`）`{{in_json}}` 走 `serde_json::from_str(raw.trim())` → `v.to_string()` **原文嵌入 JSON**（不是转成字符串），随后 `from_str` 得 `Value::Array`；
   - `compose_clips`（`executor.rs:3028-3071`）的 `Value::Array` 分支接受该内容形状；audio 走 `InputText("tone1.m4a")` → `value_to_text` → `resolve` 相对 `artifacts/`（`executor.rs:2510-2528`），与 `real_compose_run` 把夹具拷进 `artifacts/` 一致。
6. **断言与生产行为一致**（`src/video.rs:775-862`、`src/executor.rs:2549-2614`）：`-map [vout]`、`-map 1:a?`、`-c:a aac`、`-shortest`、`-c:v libx264 -preset veryfast -pix_fmt yuv420p -r {fps} -movflags +faststart`，输出临时文件 `project/video/compose-{attempt}-{pid}.mp4` 读后删除，产物名由 `write_artifact_bytes(node_id="v", tag="compose", attempt=1)` 生成 `v-compose-1.mp4`（`store.rs:173-192`），事件文本 `composed {file} ({w}x{h}, {fit})`（`executor.rs:2600-2603`）——测试对 `v-compose-1` 前缀、`(1080x1920, contain/cover)` 的检查都对得上。9:16 + height 1920 → `size()` = (1080,1920)；contain=letterbox 1080×810、cover=裁切满幅，符合 `compose_clip_filter`。
7. **留档与文档数字逐条比对**（`verify-shell/`）：
   - `rev62_p8v_real.out`：20 passed / rc=0 / 3.98 s ✓；四行证据与文档引文逐字符一致（`box 1060x810 frames 105`、`box 1080x1920`、`tone1=1.021s`+`aac,audio,1.020998`、`tone4=2.020s`+`aac,audio,2.020000`）✓；
   - `rev62_p8v_noenv.out`：20 passed / rc=0 + skipped 行 ✓；
   - `rev62_cargo_ws.out`：`grep -c "test result: ok"` = 14，各段 0+35+35+6+23+13+4+26+13+32+20+13+0+0 = **220**，rc=0 ✓；
   - `rev62_smoke.out`：`336 passed, 0 failed, 336 total` / rc=0 ✓；
   - ffmpeg 二进制：64,458,752 B / 80,995,328 B ✓，`ffmpeg -version` 确为 `N-92722-gf22fcd4483` 且 `--enable-libx264` ✓，`ffprobe -version` 为 `2023-02-13-git-2296078397-essentials_build` ✓；PATH 中确无 ffmpeg/ffprobe（`command -v` 空）。
8. **对照实验鉴别力**（`rev62_cf.py` + `rev62_cf_run.out`）：三条都 `rc=101`，失败点为断言不是编译错；CF3 的 `unused variable: audio` 只是 warning，二进制仍编出；行号与现文件精确吻合——CF1 `p8_video.rs:1424:5`（`contain letterboxes…got 1080x1920`，模式确实把 contain 滤镜削成 `scale=W:H,setsar=1`，文件 `video.rs:780`，脚本用 `assert old in orig` 保证命中）、CF2 `:1519:5`（`4.017007` vs `2.020000`，模式命中 `video.rs:846`）、CF3 `:1486:5`（无音轨，模式命中 `video.rs:832`）。`restored identical: True (48156f40…)`，与当前文件 hash 一致。
9. **mtime 问题记录**：脚本第 87/91 行确实在 `copy2` 后 `os.utime(SRC, None)`，在 `finally` 里也再次刷新——与文档描述一致，修法是实的。
10. **无夸大「UI 预览」**：VERIFICATION 明确写了拼接成片未在真壳预览里点开、短音轨无补静音、单构建/单平台等缺口，没有把未做说成做了；也未把未验证项写成已验证（例外见下 NOTE-3 一处措辞）。

---

## 发现

### 高
无

### 中
无

### 低

1. **cover 断言无法区分「裁切」与「拉伸」**（`tests/p8_video.rs:1462-1467`）
   `assert!(cw >= 1040 && ch >= 1900)` 只证明「没有黑边」。若把 `video.rs:783` 的 cover 分支改成裸 `scale={w}:{h}`（拉伸），testsrc 的 640×480 会被拉满 1080×1920，`cropdetect` 仍给 ~1060×1920，`mp4_dimensions`、时长、事件全过——**cover 分支对「拉伸 vs 裁切」没有鉴别力**，且三条对照变异只覆盖 contain（CF1）。VERIFICATION 措辞「无黑边，4:3 被裁而不是加边」准确的一半只是「没加边」。建议补第四条变异（cover 去 `force_original_aspect_ratio=increase,crop` 改 `,setsar=1`）或在 cover 里再用一次 content-box 比例/几何断言。

2. **「aac 重编码」这一断言实际没有鉴别力**（`tests/p8_video.rs:1486-1488`、`VERIFICATION.md` 缺口段「aac 重编码」）
   夹具 `tone1.m4a` / `tone4.m4a` 生成时本身就是 `-c:a aac`（`tests/p8_video.rs:1358-1370`），probe 只看 `codec_name`，所以断言 `starts_with("aac,audio,")` **只能证明 `-map 1:a?` 把音轨接进来了**（CF3 确实靠它变红），区分不了「`-c:a aac` 重编码」与「默认 direct copy / 默认 aac 编码器」。若要真验重编码，夹具应换成非 aac 源（如 `sine → pcm_s16le` 的 wav）或断言 bit_rate/pix 变化。

3. **VERIFICATION 中「`git status` 只有 `rust/crates/musedesk-runtime/tests/p8_video.rs`」与事实不符**（`VERIFICATION.md:2760` 附近）
   实际 `git status --porcelain` 为三行：`M VERIFICATION.md`、`M rust/README.md`、`M rust/crates/musedesk-runtime/tests/p8_video.rs`（文档自身也被改）。实质结论（生产代码零改动 → dist 不重建）已由 `video.rs`/`executor.rs` 哈希与 dist 三件实测证实，但这句话字面不成立，应写成「源码零改动，仅测试 + 两份文档」。

4. **断言对单一 ffmpeg/ffprobe 构建的容忍度偏窄且未在测试内提示**（`tests/p8_video.rs:1372-1381, 1416, 1432, 1425`）
   - probe 参数写 `stream=codec_type,codec_name,duration`，实际输出是 `h264,video,3.500000`——依赖 ffprobe **内部字段定义顺序**（codec_name 在 codec_type 前），不是参数书写顺序；换构建/换版本一改顺序全红。
   - 时长写死 `,3.500000` / `,2.000000`（精确字符串），帧数写死 `"105"`，cropdetect 只给 `cw >= 1040` 的 20 px 余量（实测 1060）。
   - 文档已披露「仅此构建」，但测试失败时不会提示「换 ffmpeg 构建可能不适用」。不构成 flaky（同一构建确定性强，`cropdetect` 默认 reset=0 累积框、帧窗固定），属可移植性风险。

5. **残留临时文件断言可能空过**（`tests/p8_video.rs:1439-1447`）
   `std::fs::read_dir(...).map(...).unwrap_or_default()` 在 `video/` 目录不存在或读失败时返回空集 → `assert!(tmp_left.is_empty())` 直接通过。拿不到「路径写错/目录没建」的信号；应先断言目录存在再列。

### NOTE

1. `real_content_box`（`tests/p8_video.rs:1228-1246`）不检查 `out.status.success()`：ffmpeg 非零退出且 stderr 恰好含 `crop=` 时不会暴露；通常因无 `crop=` 而 panic，可接受，但建议补 status 断言。
2. `VERIFICATION.md` 把 `video.rs.rev62.bak` 当现存留档引用，但 `rev62_cf.py:92` 的 `finally` 里有 `os.remove(BAK)`，磁盘上已无该文件，只剩 `rev62_cf_run.out:1` 的 hash；文档里「本轮真出现过：对照后基线跑挂，日志带 unused variable: audio」的那份中途失败日志未落盘（`rev62_cf_run.out:23` 的同名 warning 是 CF3 自身的正常编译告警，不是那次事故），无法复核，只能采信叙述。
3. `VERIFICATION.md` 缺口语录「容器 2 s」没有断言或留档支撑：测试只打 `stream=…,duration`（流级），没查 `-show_entries format=duration`。
4. `-movflags +faststart`（`video.rs:856-857`）本轮**未被任何断言验证**（未检查 moov 是否在 mdat 前）；`-r 30` 只由 `nb_frames=105` 间接体现，`out["video"]["fps"]` 未断言。文档没声称验过，但缺省清单更新时别把它算进已验证。
5. `rev62_cf.py:54` 的 CF1 模式是 `…decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1[v{idx}]`，VERIFICATION 表格描述里省掉了 `pad={w}:{h}`（写成 `pad=(ow-iw)/2…`），描述与脚本字面有出入，不影响结论。
6. 夹具目录与四个 `setup(tag)` 项目目录都留在 `%TEMP%/musedesk-p8v-compose-real-*`（夹具约数百 KB），跑后不清理——与本文件既有 `setup(tag)` 一贯行为一致，非本轮新增问题。tag 全部互异（`compose-real-fx/contain/cover/audio/audiolong`），`temp_dir` 又带 pid，无并发冲突。

---

## 结论

**PASS WITH NOTES。** 核心交付成立且可复核：`p8_video.rs` 只追加了 4 个辅助函数 + 1 条 opt-in 测试（1204 → 1528 行，19 → 20 个 `#[test]`），`MUSEDESK_TEST_FFMPEG` 未设时在触碰任何文件这前就返回（零副作用、与 `rev62_p8v_noenv.out` / `rev62_cargo_ws.out` 的跳过行为吻合）；设了之后四场景的每个断言都能在 `video.rs` 的 `compose_clip_filter` / `compose_args`、`executor.rs` 的 `{{in_json}}` / `compose_clips` / `run_compose` 里找到对应实现，`real_compose_run` 的 `InputText → Transform({{in_json}}) → VideoCompose.clips` 与 audio 端口确实走的是「JSON 原样嵌入 + 数组形状」那条路。留档数字、哈希、版本串、行号、rc、`restored identical`、dist 三件体积/哈希逐条与磁盘一致，三条对照变异都红在目标断言（`:1424` / `:1519` / `:1486`）且是 `assert old in orig` 保证命中真实源码行的真变异，mtime 问题及其修法（`os.utime`）如文档所述。没有 HIGH/MED 项；五条 LOW 里真正需要动一下的是：cover 分支缺鉴别力（缺第四条变异）、「aac 重编码」断言只证到音轨存在、`git status` 那句话字面不实、probe/crop 断言对构建的容忍度偏窄且无提示、残留检查可空过——这五条都不动生产代码，改测试五六行或改文档措辞即可，不阻塞本轮结论。

### 审议后修复（rev62）

- **低 #1（cover 断言对「拉伸 vs 裁切」无鉴别力）→ 已修**：新增夹具 `clipD.mp4`（640×480 灰底 + 左上角 100×100 红块）与 `real_pixel`（`crop=2:2:x:y` → `rawvideo rgb24`，yuv420p 的 crop 要偶数尺寸），新场景「cover 裁不是拉」：cover 放大到 2560×1920 再居中裁 1080×1920 → 红块落在裁切窗外，`real_pixel(4,4)` 实测 `rgb(128,128,128)`（灰）。对照补 **CF4**（cover 去 `:force_original_aspect_ratio=increase,crop={w}:{h}` → 拉伸）红在 `p8_video.rs:1535` `cover crops the 4:3 clip (box cut off -> pixel (4,4) gray), got rgb(253,0,0)`，rc=101。
- **低 #2（`aac` 断言只证到音轨存在，不证重编码）→ 已修**：`tone1` / `tone4` 改为 PCM s16le 的 `.wav`（`-c:a pcm_s16le`），输出音轨是 `aac,audio,…` 才过；CF3 仍红在 `:1551` `audio is re-encoded to aac: h264,video,2.000000`。
- **低 #3（VERIFICATION「git status 只有 p8_video」字面不实）→ 已改口径**：写成「工作区改动只有测试文件 + 本轮两份文档（VERIFICATION.md / rust/README.md）」；源码零改动仍由 `video.rs` `48156f40…` / `executor.rs` `028d858c…` 哈希与 dist 三件实测支撑。
- **低 #4（断言对构建敏感、无提示）→ 未放松断言（保持严格），已在 VERIFICATION 缺口写明**：ffprobe csv 字段顺序按构建内部定义（本机实测 `codec_name,codec_type,duration`）、时长写死 `3.500000` / `2.000000`、cropdetect 宽度只留 20 px 余量（实测 1060）；换构建可能全红，只在本机这一份跑过。
- **低 #5（tmp 残留断言可空过）→ 已修**：先 `assert!(video_dir.is_dir(), "video dir must exist after a compose run")` 再列 `compose-*`。
- **NOTE #1（`real_content_box` 不查退出码）→ 已修**：加 `assert!(out.status.success(), "cropdetect failed: …")`。
- **NOTE #2（备份文件）→ 已在 VERIFICATION 写明**：`video.rs.rev62.bak` 在脚本 `finally` 删除，只剩 `rev62_cf_run.out` 首行的 sha256 `48156f40bef1ccbb…`；那一次「对照后基线跑挂、日志带 unused variable: audio」的中途日志未落盘，已在文中标注为叙述。
- **NOTE #3（「容器 2 s」无断言）→ 已修**：两个 audio 场景各加 `ffprobe -show_entries format=duration -of csv=p=0` 以 `2.0` 开头的断言。
- **NOTE #4（`+faststart` / fps 未断言）→ 已写进缺口**：`-movflags +faststart` 本轮没有断言，`-r 30` 只由 `nb_frames=105` 间接体现，`out["video"]["fps"]` 未单独断言。
- **NOTE #5（CF1 描述省了 pad 尺寸）→ 已改**：表里逐字写 `:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=black`。
- **NOTE #6（夹具留 `%TEMP%`）→ 已写进缺口**：与既有 `setup(tag)` 行为一致，不清理。

**修复后重测**（`verify-shell/`）：`rev62_p8v_real.out` 20 passed / rc=0（4.36 s，五行证据含 `pixel(4,4)=rgb(128,128,128)`、`tone1=1.000s` + `aac,audio,1.000000`、`tone4=2.020s` + `aac,audio,2.020000`）；`rev62_p8v_noenv.out` 20 passed / rc=0（2.46 s，带 skipped 行）；`rev62_cargo_ws.out` 220 passed / 14 段 / rc=0；`rev62_smoke.out` 336 passed / rc=0；`rev62_cf_run.out` CF1–CF4 全 rc=101（`:1470` / `:1589` `aac,audio,4.000000` / `:1551` / `:1535` `rgb(253,0,0)`），`restored identical: True (48156f40bef1ccbba1b5695f7f5a6f891ba6f9e869002941e7199037dbfc449f)`。`p8_video.rs` 终态 1603 行、sha256 `f9bd5765ca63c01e…`。

---

## rev63：P8.43 `video_compose` 短音轨补静音（`-af apad`）（第五十轮，代码轮）审议

- 审议者：独立只读 sub-agent `agent-e702c44d-9d9e-4ecf-8693-ed35b753fd71`（全文留档 `verify-shell/rev63_review.md`）
- 对象：`video.rs`（978 → 993，`3050a6bbecdc7ed2…`）、`tests/p8_video.rs`（1603 → 1607，`3765511e9e81cb4d…`）、`VERIFICATION.md` rev63 节、`rust/README.md` 第五十轮段、`verify-shell/rev63_*`、`dist/` 三件
- 结论：**PASS WITH NOTES**（高 0 / 中 1 / 低 8 / NOTE 3）

### 发现

#### 高
无

#### 中
1. **`apad` 的终止完全依赖 `-shortest`，而 ffmpeg 子进程没有超时**（`executor.rs:2551-2553`）——`Command::new(&ffmpeg).args(&args).output()` 无超时、`ffmpeg` 缺省取 PATH（`:2536-2540`）；「ffmpeg 会自己结束」靠 `-shortest` 压住无限的 `apad`（实测去掉 `-shortest` 只留 `-af apad`：6 s 后仍在写、文件涨到 786,480 B、`timeout` rc=124）。换别的 ffmpeg 构建对 `apad`/`-shortest` 处理不同 → 无限写盘 + 节点永不返回 + 无中止手段。两种修法：给子进程加超时/kill，或把终止条件从 `-shortest` 摘下来（已知画面总时长用 `apad=whole_dur=…` / `-t`）。

#### 低
1. **文档说「加 4 条断言」，实为 5 条 `assert!`**（`VERIFICATION.md` rev63 节 3 处）——`video.rs:955-963` 是 5 条。
2. **「同一把 ffmpeg 4.1」不实**——ffmpeg `N-92722-gf22fcd4483`（2018-12，4.1-era）+ ffprobe `2023-02-13-git-2296078397`，两个构建差 4 年。
3. **「两种都在 1 s 内出片（无挂起）」不可复现**——实测冷启动 2.62 s、另两次 1.06 s / 0.52 s；应写 rc=0 正常结束 + 实测数字。
4. **`rev63_cf.py` docstring 仍写「三处」**（实际四处：timeout、rc 判据、CF2 `-t 5`、CF5）。
5. **CF 收尾判据把超时 124 也算红**（`all(rc != 0 …)`）——应收紧为 `all(rc == 101 …)`。
6. **无音频分支的结构性断言偏脆**（`video.rs:962-963` 子串匹配 token）——属合理契约，可保留（可选改 token 断言）。
7. **子串断言可被路径误伤**（输入/输出路径含 `apad` / `-shortest` 字面会假命中）——本用例路径 `out.mp4` / `a.mp4` 不含，无实际影响。
8. **`1.95` 下界余量 50 ms 偏紧**（实测 2.020）——与已登记的「断言对构建敏感」同类。

#### NOTE
1. 补的静音电平未断言（只断言时长，不验 `-91 dB` 数字静音）——已列缺口。
2. `-map {i}:a?` 映该输入全部音轨，多音轨混合未验——已列缺口。
3. `-af` 是输出音频简单滤镜；若将来音频进 `-filter_complex` 图，`-af` 必须移进图里——该前提未写进代码注释。
4. `rust/README.md` 第四十九轮段里的历史「Still open」不必改。

### 结论
**PASS WITH NOTES。** 生产改动只有一处（音频分支加 `-af apad`，`video.rs:841-852`）；单测 5 条 `assert!`、真跑断言收紧为 `(1.95..=2.3)`、五条对照变异 CF1–CF5 全 rc=101、恢复后 `restored identical: True (3050a6bb…)`；`cargo test --workspace` 220 passed、ui_smoke 336 passed；release 重建 2m 38s、dist 三件哈希可复核；`-shortest` 是 `apad` 唯一终止条件为实测确认。中 #1 登记为缺口；低 #1–#5 为文档/脚本口径问题；低 #6–#8 与 NOTE 保持现状并写进缺口。

### 审议后修复（rev63）

- **中 #1（子进程无超时 + 对 `-shortest` 终止的依赖）→ 已登记为缺口，本轮未改生产代码**：写入 `VERIFICATION.md` 缺口段最前一条（含 `executor.rs:2551-2553` / `:2536-2540` 定位、去 `-shortest` 6 s 挂起 rc=124 的实测、两种修法 `超时/kill` 或 `apad=whole_dur=…` / `-t`），并标明「本轮记录未改」；作为下一轮方向。
- **低 #1（「4 条断言」×3）→ 已改**：`加 4 条断言：有音频时` → `加 **5 条 `assert!`**（:955-963）：有音频时`；`含新 4 断言` → `含新 5 条断言`；`的 4 条新断言未在 CF 里` → `的 5 条新断言未在 CF 里`。
- **低 #2（「同一把 ffmpeg 4.1」）→ 已改**：写为本机 ffmpeg `N-92722-gf22fcd4483`（2018-12 构建，4.1-era）+ ffprobe `2023-02-13-git-2296078397`（两个构建相差 4 年）。
- **低 #3（「1 s 内出片」）→ 已改为可复现口径**：「两种都正常结束（rc=0、无挂起；1080×1920 单条手工命令冷/热启动分别量到 1.06 s / 0.52 s，`time` 在 shell 里）」。
- **低 #4（cf docstring「三处」）→ 已改**：docstring 写明五条变异（CF1–CF5）+ `-t 5` 原因 + rc==101 判据。
- **低 #5（CF 判据把 124 当红）→ 已改**：`rev63_cf.py` 收尾判据收紧为 `all(rc == 101 for rc in rc_all)`，docstring 标注「rc 必须 == 101；124=超时 不算红」；VERIFICATION 的 CF 段同步写成「四处改动 + rc==101 判据」，并已用修后脚本重跑留档 `rev63_cf_run.out`（`all rc: [101, 101, 101, 101, 101]`、CF1 `:1471` / CF2 `:1566` `aac,audio,5.000000` / CF3 `:1552` / CF4 `:1536` `rgb(253,0,0)` / CF5 `:1566` `aac,audio,1.000000`、`restored identical: True (3050a6bb…)`）。
- **低 #6（无音频分支结构性断言偏脆）→ 保留不改**：`compose_args(..., None, ...)` 的结构性契约值得钉住；子串断言换 token 断言属可选优化，不动。
- **低 #7（子串断言可被路径误伤）→ 保留不改**：本用例输入输出路径 `a.mp4` / `out.mp4` 不含 `apad` / `-shortest`，无假命中面；若将来改夹具名再看。
- **低 #8（`1.95` 下界余量 50 ms）→ 保留不改**：实测 2.020，与已登记的「断言对构建敏感」同属一类，缺口已写明区间 `1.95–2.3`。
- **NOTE #1–#3 → 写进缺口不再动**：静音电平未断言、多音轨混合未验、「`-af` 若进 filter_complex 须移进图里」的前提未写注释（代码注释只写 `apad` 语义与 `-shortest` 作用）；**NOTE #4** 历史段不改。

**修复后重测**（`verify-shell/`）：`rev63_cf_run.out` 已用修后脚本重跑，五条 CF 全 rc=101、恢复后 sha `3050a6bbecdc7ed2aec582a512efb271a37a978c66cda1c94d1a3de66c6f4fd1` 与备前一致；`rev63_p8v_real.out` 20 passed / rc=0（4.79 s，`tone1=2.020s`、`tone4=2.020s`）、`rev63_p8v_noenv.out` 20 passed / rc=0（2.54 s，带 skipped 行）、`rev63_cargo_ws.out` 220 passed / 14 段 / rc=0、`rev63_smoke.out` 336 passed / rc=0 均未受文档改动影响（生产/测试代码自 CF 重跑后无改动）。

---

## rev64：P8.44 `video_compose` 子进程墙钟上限（`timeoutSec`，默认 120 s）+ kill（第五十一轮，代码轮）审议

- 审议者：独立只读 sub-agent `agent-b779e721-d610-4902-ac4d-9878331edd89`（全文留档 `verify-shell/rev64_review.md`）
- 对象：`video.rs`（993 → 1142，`c526eaa7…`）、`executor.rs`（`f764af46…`）、`catalog.rs`（`1c7e364a…`）、`tests/p8_video.rs`（1607 → 1716，`4c5d4dd3…`）、`VERIFICATION.md` rev64 节、`rust/README.md` 第 51 轮段、`verify-shell/rev64_*`、`dist/` 三件
- 结论：**PASS WITH NOTES**（高 0 / 中 1 / 低 8 / NOTE 5）

### 发现

#### 高
无

#### 中
1. **默认 120 s 上限与实际片长无关，长拼接在慢机上会被误杀，且判成不可重试的 config 错误，UI 也没有 timeoutSec 输入框** — `video.rs:55` / `executor.rs:2582`（`NodeFail::config`）/ `app.js:1499-1506,2293-2299`（compose 检查器只有 aspect/height/fps/fit/ffmpegPath）/ `DESIGN-video.md:92`（仍写旧 `default_config`）。建议：检查器补 1..=3600 数值框、同步设计文档、错误文案写清可调大 `config.timeoutSec`。

#### 低
1. 留档数字与日志不一致：`rust/README.md:1885` 同段里既有 `1.043927s`（旧）又有 `1.0221374s`；`VERIFICATION.md` 写 CF1「4.33 s」而日志是 `4.34s`。
2. `rev64_p8v_noenv.out` 里没有 skipped 行（未加 `--nocapture`，passing 测试的 `eprintln!` 被吞）——文档「带 skipped 行」失实。
3. `VERIFICATION.md` 第 2818 行（catalog bullet）行尾是裸 LF。
4. `ChildError::Spawn` 混装「日志创建失败」与「spawn 失败」，执行器一律报 `ffmpeg not found`。
5. 超时分支 `let _ = child.kill(); let _ = child.wait();`：kill 失败后 `wait()` 仍无限阻塞、失败被静默。
6. 测试时序余量偏窄（`ping -n 3` ≈ 2 s 对 1 s 上限只留 ~1 s），且留下 `%TEMP%\musedesk-p8v-compose-timeout-bin-<pid>` 目录（核对时已有 19 个）。
7. `ChildError` 的 `Display` impl 无调用方。
8. 文档行号区间 `:887-907` 略偏（`ChildError` 到 901、`Display` 到 910）。

#### NOTE
1. `TimedOut { secs }` 是配置的上限秒数而非实际耗时（<1 s 入参会显示 `after 0s`）。
2. 到点竞态：`Ok(Some)` 优先于超时判断，窗口微秒级，不构成问题。
3. 临时文件方案正确：四条路径后 `%TEMP%` 无 `musedesk-child-*` 残留；读 log 不截断。
4. 旧 `output()` 的 stdout 无人依赖；生产 `Command::new` 只剩 `executor.rs:2555` 一处。
5. 孤儿孙进程（`.cmd` 包装层）限制已记录；`stdin(null)` 对 `-y` 无副作用；命名与既有风格一致。

### 结论
**PASS WITH NOTES。** 实现、错误映射、配置校验、常开 kill 测试与文档主体扎实，哈希/行号/日志/CF/计数/dist 逐条核对一致；中 #1（固定上限误杀面 + 面板缺字段 + 设计文档未同步）与低 #1–#6 处置后重跑，低 #7–#8 已修；无阻断问题。

### 审议后修复（rev64）

- **中 #1（固定 120 s 与片长无关 / 非重试 config 错误 / 无面板字段 / 设计文档未同步）→ 已修（默认值保持 120）**：
  - 错误文案改为 `video_compose {id}: ffmpeg timed out after {secs}s and was killed (raise config.timeoutSec, max 3600, for a longer compose): {tail}`（`executor.rs:2590`），直接指明调大哪个键；保持 `NodeFail::config`（超时通常是确定性失败，重试只会把同样的等待再做一遍、还可能循环）。
  - UI 面板：`index.html:252` 加 `ins-compose-timeout`（`1–3600，默认 120；到点 kill`）；`app.js:1506` 回填、`:2301` 监听 `clampCfgNum(..., "timeoutSec", 1, 3600)`；`ui_smoke.mjs` mock `defaultConfig` 加 `timeoutSec: 120`、`:1021` 补回填断言、`:1046-1054` 三条 clamp/sync 断言、保存断言含 `timeoutSec === 90`。
  - `DESIGN-video.md`：`default_config` 补 `"timeoutSec": 120`，补校验范围（`height/fps/fit/timeoutSec`）与「子进程墙钟上限（P8.44 rev64）」段（机制、超时文案、`kill()` 失败处理、Windows 无进程组 kill 限制）。
  - 缺口段写明：固定上限与片长无关，极长拼接在慢机上可能被 120 s 误杀（非重试，文案已提示调大；上限 3600；面板已可填）。
- **低 #1（README 旧数字 / CF1 秒数）→ 已改**：README 第 51 轮段整段重写为最终数字（`[real-ffmpeg timeout] killed after 1.0417427s` 等）；VERIFICATION 的 CF1 改为重跑后的 `6.33 s`。
- **低 #2（noenv 无 skipped 行）→ 已修**：`rev64_p8v_noenv.out` 用 `-- --nocapture` 重生成，日志含 `skipped: MUSEDESK_TEST_FFMPEG is not set (real-ffmpeg compose is opt-in)` 与 `[compose-timeout] killed at 1.1261729s`，21 passed / rc=0。
- **低 #3（裸 LF 行）→ 已修**：rev64 节整节以 CRLF 重写；全文 `bare-lf 0`。
- **低 #4（Spawn 混装日志失败）→ 已修**：`ChildError` 加 `Log(String)` 变体（`video.rs:899-908`），executor 映射为 `cannot capture ffmpeg stderr: {m}`（`:2574-2576`）。
- **低 #5（kill 失败后阻塞 wait）→ 已修**：deadline 分支 `match child.kill()`：`Ok(())` → `wait()` 后 `TimedOut`；`Err(e)` → 先 `try_wait()`（竞态中其实已退出就取 `Exited` 状态），否则返回 `ChildError::Kill(e)`（`video.rs` `:965-981`），executor 映射为 `cannot kill ffmpeg ({ffmpeg}) at the {timeoutSec}s cap: {m}`（`:2577-2580`）——保证必返回、不再静默。
- **低 #6（时序余量 / `%TEMP%` 残留）→ 已修**：`hanging_ffmpeg` 改为 `ping -n 4` / `sleep 3`（约 3 s，两侧各留 ~2 s 余量）；等待改为 `sleep(4000)`（`:1284`）；测试末尾 `remove_dir_all(&bin_dir)`（`:1290`）。
- **低 #7（无用 Display）→ 已修**：删掉 `ChildError` 的 `Display` impl，各变体自带消息由 executor 按变体映射。
- **低 #8（行号区间）→ 已改**：文档写 `ChildOutcome :887-894`、`ChildError :899-908`、`run_child_with_timeout :923`。
- **NOTE 1–5 → 不改/已记录**：`secs` 语义在 `ChildOutcome::TimedOut` 注释写明是「the cap that fired」；竞态由新 `try_wait` 兜底；`%TEMP%` 清理与 stdout 无依赖已由复审实测核过；孙进程限制写进 DESIGN 与缺口。

**修复后重测**（`verify-shell/`，全部重跑）：`rev64_kill.out` 1 passed / rc=0（5.12 s，`killed at 1.0880498s`）；`rev64_p8v_real.out` 21 passed / rc=0（5.33 s，含 `[real-ffmpeg timeout] killed after 1.0417427s`、`[compose-timeout] killed at 1.0806047s`）；`rev64_p8v_noenv.out` 21 passed / rc=0（5.22 s，带 skipped 行）；`rev64_cargo_ws.out` 222 passed / 14 段 / rc=0；`rev64_smoke.out` **339 passed** / rc=0（+3 条 P8.44 断言）；`rev64_cf.py` 重跑四条全 rc=101（CF1 `:1265`、CF2 `:1285`、CF3 `:1265` `after 0s`、CF4 `video.rs:1111`），`restored identical: True (ef6dcea2…, 8c076b01…)`；release 重建 **1m 29s / exit=0**，dist 三件：exe **8,562,176 B** `2c056005…`、README.txt 2,845 B `57996938…`、zip **2,742,526 B** `4e0c11ab…`（成员解压 sha 与散装全等）。最终源码哈希：`video.rs` 1155 行 `ef6dcea2…`、`executor.rs` 3467 行 `8c076b01…`、`tests/p8_video.rs` 1718 行 `04cae7e6…`、`catalog.rs` `1c7e364a…`、`app.js` `c660f5be…`、`index.html` `28c9f09a…`、`ui_smoke.mjs` `831c7b8f…`、`DESIGN-video.md` `3f07b6e4…`。

## rev65：P8.45 `ui_smoke.mjs` 临时目录清理竞态修复（等浏览器退出 + 重试删除）（第五十二轮，脚本轮）审议

- 审议者：独立只读 sub-agent `agent-e64839d7-ee5e-420d-8601-baad133325ca`（全文留档 `verify-shell/rev65_review.md`）
- 对象：`rust/scripts/ui_smoke.mjs`（1713 → 1742 行，`4a2dce7b…`，审议时的修复稿）、`VERIFICATION.md` 新节、`rust/README.md` 第 52 轮段、`verify-shell/rev65_*`
- 结论：**PASS WITH NOTES**（高 0 / 中 1 / 低 7 / NOTE 若干）

### 发现

#### 高
无

#### 中
1. `ui_smoke.mjs:1647-1648` 注释「leaked into %TEMP% **on every run** (68 runs = 1.36 GB)」与自身证据矛盾（HEAD 探针 2/3、CF1 1/2、文档写概率约 2/3）；改为「on most runs (a 3-run probe of the old code leaked 2/3; 68 leftover dirs = 1.36 GB by rev64)」。

#### 低
1. 行数 1742 不是 1743（VERIFICATION 两处、README 一处）。
2. `VERIFICATION.md` 末尾多一个空行 → `git diff --check` rc=2（`new blank line at EOF`）。
3. `VERIFICATION.md` 新 `###` 标题前缺空行（其它小节前都有）。
4. helper 行号区间 `:1646-1674` 应拆成注释 1645-1648 / helper 1649-1674。
5. `await waitChildExit(child, 3000)` 返回值被丢弃：3 s 后仍活着没有任何日志，与「删除失败」混在同一句 `temp dir left behind`。建议加 `browser still alive 3 s after kill: pid N` 诊断行并登记缺口。
6. `rev65_cf.py`：`os.utime` 取的是备份文件 stat（应取原文件 `orig_stat`）；`assert` 在 `try` 之外，失败会留 `.rev65.bak`；CF1 只换 `stopBrowser` 函数体（调用点仍在 `finally`），不是 HEAD 的完整控制流，文档应写明；「HEAD 探针 3 次漏 2/3」无落盘日志，smoke / CF 的 rc=0 没写进 `.out`。
7. 缺口段 157 MB 明细（`fences-*` 26.6、`p8v-compose-real-*` ≈62.7、`media-reply-*` 8.4、p3/p5/p6/p7/p8/ref/rev 等前缀）；另缺两条：无常驻断言保证干净 smoke 不留新目录；`child` 无 `on("error")`（`spawn` 失败跳过清理，既有问题）。

#### NOTE（节选）
- `waitChildExit` 先查 `exitCode`/`signalCode` 再挂 `once("exit")`，间隙同步不漏事件；超时后的残留监听器只对已 settled 的 promise 再 resolve（无害）。
- `stopBrowser()` 幂等（死进程 `kill()` 返回 false；`rmSync(force)` 对不存在目录是 no-op）；每进程实际只走一次。
- `finally` 不会掩盖 CDP 异常（kill / wait / removeWork / sleep / console.error 都不抛）；`try` 内 `ws`/`send`/`pending` 改块级且之后不再引用。
- 339 条断言路径逐字节未变，成功 stdout 不变（341 行）。

### 核验通过（审议者实查）
- HEAD `251b80b`；`git status --short` 3 个 ` M` + 无未跟踪；`ui_smoke.mjs` 125,251 B、sha256 `4a2dce7b2a2bb69c63e309557e24df78b92d294ada6888c5158774a1c2ca5327`、CRLF 1742、bare LF 0；HEAD 版 1713 行 / 122,380 B、旧清理在 `:1691-1696`。
- 行号：`waitChildExit` 1649-1657、`removeWork` 1658-1669、`stopBrowser` 1670-1674、`await stopBrowser()` 1687、`try … finally` 1691-1724。
- 三份 smoke 日志各 341 行、FAIL 0；`rev65_cf_run.out`：CF1 1/2 泄漏、CF2 0/4，`restored identical: True 4a2dce7b2a2bb69c | dirs left: 68`。
- `%TEMP%`：ui-smoke 68 个、顶层条目 68/68 `('profile', 'style.css')`、1,364.3 MB；`musedesk-*` 8,338 项 1,521.8 MB；余 157.4 MB；最新 12-21 19:49。

### 审议后修复（rev65）

- **中 #1 → 已改**：注释改为 `on most runs (a 3-run probe of the old code leaked 2/3; 68 leftover dirs = 1.36 GB by rev64)`（`ui_smoke.mjs:1649`）；VERIFICATION 背景段同步写「概率性竞态，不是每次都漏」。
- **低 #1 → 已改**：最终行数 **1744**（复审后修复又加一行：超时诊断）。VERIFICATION / README 全段用最终值重写：`ui_smoke.mjs` 1713 → 1744 行、125,398 B、sha256 `3dbf0205d9236987…`。
- **低 #2 → 已改**：`VERIFICATION.md` 删掉末尾空行；重写后 `git diff --check` rc=0（文件 542,158 B、CRLF 2882、bare LF 0）。
- **低 #3 → 已改**：新 `### P8.45 rev65` 标题前补空行。
- **低 #4 → 已改**：行号重算为注释 `:1646-1650`、`waitChildExit :1651-1659`、`removeWork :1660-1671`、`stopBrowser :1672-1677`、早退 `await stopBrowser()` `:1690`、`let res; try … finally` `:1694-1727`（VERIFICATION、README、注释、review 注记一致）。
- **低 #5 → 已修**：`stopBrowser()` 改为
  `if (!(await waitChildExit(child, 3000))) console.error("browser still alive 3 s after kill: pid " + child.pid);`
  再 `removeWork`；缺口段登记「3 s 超时只打日志、不再杀一次、不改 exit code」。
- **低 #6 → 已修 `rev65_cf.py`**：`orig_stat = os.stat(SCRIPT)` 先取；`assert` 移进 `try`（失败也走 finally 还原并删 `.rev65.bak`）；docstring 注明 CF1 只换 `stopBrowser` 函数体、调用点仍在 `finally`；CF2 的 WAIT 变异串改为新的两行 `if (!(await waitChildExit(...))) …`。另新增 `verify-shell/rev65_smoke_run.out` 记录 3 次 smoke 的 `rc=0` 与目录数 `68 -> 68`（补「rc 未落盘」）。HEAD 探针 3 次漏 2/3 一项仍只有对话记录（未补脚本），缺口/审议均写明。
- **低 #7 → 已改**：缺口段列全 157 MB 明细与前缀，并补两条缺口（无常驻断言、`child` 无 `on("error")`）。
- **修复后重测（全用最终代码 `3dbf0205d9236987…`）**：`rev65_smoke1/2/3.out` + `rev65_smoke_run.out`：3 次 `rc=0` / `339 passed` / 目录数 68 → 68；`rev65_cf_run.out`：CF1 **1/3**（run 3 LEAK 1 dir，profile/ in 1，rc 0 / 339）、CF2 **0/4**、`restored identical: True 3dbf0205d9236987 | dirs left: 68`、脚本 rc=0；`node --check` 通过；唯一未跑的是 CF 首轮遇到 `WAIT` 串过期导致的 AssertionError（已修变异串，`finally` 正常还原，脚本 sha 未变），重跑后为上述结果。
- 最终落定：`rust/scripts/ui_smoke.mjs` 1744 行 / 125,398 B / `3dbf0205d9236987…`；`VERIFICATION.md` 542,158 B / `df0d407f6a5f9f10…` / CRLF 2882 / bare LF 0；`rust/README.md` 197,425 B / `85d954812fbf8f47…` / CRLF 2058 / bare LF 0；`git diff --check` rc=0。

## rev66：P8.46 圆桌（群聊）搭建教程做进面板（第五十三轮，UI 轮）审议

- 审议者：独立只读 sub-agent `reviewer-rev66`（全文留档 `verify-shell/rev66_review.md`）
- 对象：工作区 6 个未提交文件（HEAD `2d42d68`）：`index.html` 26,952 B `d11284df…`、`app.js` 84,629 B `d3174fac…`、`style.css` 30,082 B `6ca898a0…`、`ui_smoke.mjs` 129,787 B `20e17efb…`、`VERIFICATION.md`、`rust/README.md`；dist 已是 rev66 第一版（exe 8,565,760 B `5268cadf…`）
- 结论：**VERDICT: REVISIONS_REQUIRED**（高 0 / 中 4 / 低 5 / NOTE 若干；全为小改：4 处文案 + 2 行 JS + 1 条断言，改完即可 PASS）

# rev66 独立审议 — P8.46 圆桌教程集成进面板（第五十三轮，UI 轮）

- 审议者：独立只读 sub-agent reviewer-rev66
- 审议时间：2026-12-21
- 形态：只读（未修改/创建/删除/暂存任何文件，未跑 smoke / cargo；只跑 git status/diff/log/show/check、sha256sum、wc、sed/grep、python 只读解析、tasklist、ls）
- 审议对象：工作区未提交改动（HEAD `2d42d68`），`git status --short` 仅 6 个 `M`，`git diff --stat` = 6 files, 530 insertions(+), 6 deletions(-)，`git diff --check` rc=0 干净：
  - `VERIFICATION.md` 553,067 B / 2,934 行 / CRLF 0 bare LF / sha256 `b97d8061d0f068ef…`（+52）
  - `rust/README.md` 205,091 B / 2,060 行 / CRLF 0 bare LF / sha256 `adb957c7967de0a8…`（+2）
  - `rust/apps/desktop/ui/index.html` 26,952 B / 434 行 / LF / sha256 `d11284df076e9f41…`（+131）
  - `rust/apps/desktop/ui/app.js` 84,629 B / 2,465 行 / LF / sha256 `d3174fac57c92b2a…`（+74/-6）
  - `rust/apps/desktop/ui/style.css` 30,082 B / 1,746 行 / LF / sha256 `6ca898a0169dcdb3…`（+182）
  - `rust/scripts/ui_smoke.mjs` 129,787 B / 1,833 行 / CRLF 0 bare LF / sha256 `20e17efbc76175ca…`（+89）
  - 留档 `verify-shell/`：`rev66_smoke.out`、`rev66_cargo_ws.out`、`rev66_cf.py`+`rev66_cf_run.out`、`rev66_dist.py`+`rev66_dist.out`、`rev66_shot.mjs`、`shots-rev66/{wb_header,guide_default,guide_step5,guide_bottom}.png`、`rev66_build.log`、`rev66_cleanup.out`；无 `app.js.rev66.bak` 残留。
  - dist：`dist/MuseDesk/MuseDesk.exe` 8,565,760 B `5268cadf61eae75f…`（== `rust/target/release/musedesk-desktop.exe`）；`MuseDesk.exe.old-20261221` 8,562,176 B `2c056005…`（在，PID 6264 在跑）；`README.txt` 4,161 B `3ae2b35e2c7fef5a…`；zip 53,880,446 B `ac227d1b0ab1e4fc…`。
- 结论：**VERDICT: REVISIONS_REQUIRED**（代码、断言、留档、构建产物、dist 全部实测成立；但本轮核心交付「教程文案与实现一致」有 3 处事实错误，另有 1 个侧栏折叠时步骤按钮失效的边角 bug。全部是小改：4 处文案 + 2 行 JS + 1 条断言，改完即可 PASS）

## 发现

高：无。

中：
1. **第 4 步「每个输入端口只接一条线，重连会替换旧的」与实现不符**（`index.html:357`；`VERIFICATION.md:2894`、`README.md:1889` 同句）
   - `edgeVerdict`（`app.js:852-879`）只拒绝完全相同的边；`connectPorts`（`app.js:881-893`）直接 `g.edges.push(...)`，不删同一输入口的旧边；后端 `graph::validate`（`graph.rs:101-124`）不限制入度；`resolve_inputs`（`graph.rs:415-441`）按 `graph.edges` 顺序 `map.insert(e.to.port, v)` → 后连的边静默覆盖先连的边，旧边仍留在画布上且可点。
   - 建议（二选一）：改文案为「同一输入端口可以连多条，但只有最后连的那条生效；要换源先点旧线删除再连」；或在 `connectPorts` 里 push 前 `g.edges = g.edges.filter((e) => !(e.to.node === to.node && e.to.port === to.port))`（这才是「重连替换」）。同步改 README / VERIFICATION。
2. **第 6 步「暂停 / 取消 在两次发言之间生效」：取消对，暂停不对**（`index.html:385`；`README.md:1889` "pause/cancel land between turns"）
   - 取消：`run_group_chat` 每轮开头 / 委派前 / 决策前 `poll_cancel()`（`executor.rs:1546、1703、1820`），确实在两次发言之间生效，已发出的派发不打断。
   - 暂停：`run_group_chat` 里没有任何 pause 检查；暂停是 reducer 输入 `GraphInput::Pause`（`graph.rs:607-616`），只在节点之间 `enqueue_ready` 生效；运行中 `project_pause` 经 `run_project_step` 的 `RunningGuard::try_enter` 直接返回 `STEP_BUSY`（`bot_cmds.rs:1467-1470`），且 UI 在 `wb.busy` 时把暂停按钮置灰（`app.js:1557`）。整场群聊是一个 `RunNode`，暂停要等整场跑完才生效。
   - 建议文案：「取消在两次发言之间生效；暂停要等当前节点（整场群聊）跑完才生效（运行中暂停按钮是灰的）」。
3. **第 6 步「右侧「事件」会逐轮打印谁发了言、审核给了什么 VERDICT、有没有打回」与实现不符**（`index.html:379`；README/VERIFICATION 重复）
   - `run_group_chat` 只记 `node.group_turn`，text 是 `round {N} · done ({n} chars)` / `failed: …`（`executor.rs:1620-1625、1632-1637`）；`bot_id` 在事件 JSON 里但 UI 事件列表只渲染 `ev.type` + `ev.text`（`app.js:1726-1735`）→ 无发言者名字、无 VERDICT、无打回。打回耗尽 / max_turns / treated as pass 的 warning 只在节点 output JSON 的 `warnings`（`executor.rs:1542、1658-1661、1672-1674、1917`），UI 不显示（卡片只显示 `out` 前 220 字，`app.js:1628、1644-1648`）。
   - VERDICT 实际可见位置：`out` 文本（`render_group_transcript` 给审核条目加 `· VERDICT: {v}`，`executor.rs:3214-3216`）、每轮产物 `{node}-r{r}-t{t}-{botId}-{attempt}.md`（`store.rs:151-168`）、`runs.<node>.output.verdict`（state.json）。
   - 建议：要么在 executor 补一条带 verdict / rework 的事件（动 Rust），要么改文案为「节点卡片 / 产物里看每轮发言与 VERDICT；打回与 max_turns 的 warning 写在 state.json 的 output.warnings」。
4. **侧栏折叠时，教程第 0 / 1 步按钮打开的表单不可见**（`app.js:2277-2286` + `2115-2124` + `2178-2187`）
   - `.sec-body.collapsed { display:none }`（`style.css:1681-1683`），折叠状态持久化在 localStorage（`app.js:1963-1975`）。只有 `.sec-head` 的 click 处理器点到按钮时会先 `toggleSection` 展开（`app.js:1999-2004`）。`toggleBotForm(true)` / `toggleProjectForm(true)` 不展开所在 section → `#bot-form` / `#project-form` 去掉了 `hidden` 但父级 `display:none`，用户点「打开「新建 Bot」并填入示例」看不到任何变化（字段其实已填）。
   - 建议：在 `toggleBotForm` / `toggleProjectForm` 的 `open` 分支里加 `if (collapsedSections[key]) toggleSection(key)`（bots / projects）；补一条 smoke 断言（先折叠 → `guide-fill-bot` → `#bots-sec-body` 无 `collapsed` 且表单可见）。当前 smoke 恰好在前一块刚把两个 section 展开，没覆盖到。

低：
1. 第 5 步「最多发言轮次 … 按发言次数算」（`index.html:368`）不精确：`maxTurns` 把委派（`executor.rs:1718` `turns += 1`）和 auto 决策 Bot 那次（`:1835`）也算进去，doc 注释也是 "bounds the whole node"（`:1346`）。建议改「按派发次数算（发言 / 委派 / 决策 Bot 各计 1 次）」。
2. 第 7 步「`transcript` 端口 = JSON（`verdict` + `rounds` + 每轮发言）」（`index.html:394`）不精确：`extract_port` 取的是 `output["transcript"]`，即逐轮条目数组（每条含 round/botId/name/role/kind/status/text，审核条带 verdict/reason，委派条带 delegatedBy；`executor.rs:1605-1613、1646-1653、1736-1745、1906-1918`）；总 `verdict` / `rounds` / `reworks` / `turns` / `warnings` 是 output 对象的同级 key，不在 transcript 端口值里。
3. 覆层实际覆盖整个 `#workbench`（header + 画布 + 右侧检查器 / 事件 / 产物），不是「只盖画布」（`index.html:287`；`style.css:1112-1119`；`.workbench{position:absolute;inset:0}` `style.css:683-688`）。左侧 App 侧栏确实可操作（`shots-rev66/guide_default.png` 证实），但第 3/5/6/7 步让用户看的「右侧检查器 / 事件 / 产物」和 `开始` 按钮都在覆层下面，必须先关教程（关闭 / Esc / 头部按钮）。VERIFICATION「只覆盖舞台区、不盖侧栏」若「舞台区」= `#stage` 成立，但「不盖侧栏」对右侧 `.wb-side` 不成立，建议写明；smoke 的 `guide: overlay sits inside #workbench (sidebar stays usable)` 只断言 `parentElement`，没测遮挡 / 可点。
4. smoke 的 `await sleep(30)`（`ui_smoke.mjs:530`）依赖 `<details>` 的 `toggle` 事件在 30 ms 内派发（异步任务），高负载下有 flaky 可能；建议改为等一次 `toggle` 事件或轮询到 label 变化（上限几百 ms）。
5. 文档小差：`#wb-guide` 的 div 实际是 `index.html:287-414`（286 是注释、415 空行），文档写 `:286-415`；`style.css` 新段实际 1110-1290（1291 空行），文档写 `:1110-1291`；`rev66_build.log` 写 `Finished release profile ... in 1m 26s`，VERIFICATION/README 写 1m 27s（墙钟差 1 s）。

NOTE（节选）：
- 第 0 步角色 `reviewer` 只是标签，执行器判定审核身份看的是 `reviewerBotId`（`executor.rs:1457-1460、1574`）；文案本身不矛盾（第 5 步也说了选审核 Bot），可补一句「角色只是标签，真正生效的是第 5 步的审核 Bot」。
- `real-judge-A 只会答 1 / 2`：仓库内只有 `README.md:1341` run29 记录（judge 原始回复 `1`、scores A→1 B→2）可佐证，属用户工作区的 Bot，无法从仓库进一步核实，作为经验提示可接受。
- `role="dialog"` + `aria-labelledby` 指向存在的 `#wb-guide-title`；无 `aria-modal`、打开时不移动焦点（非模态可接受，可考虑打开时 focus `#wb-guide-close`）。
- 打开覆层后 `#wb-guide-btn` 被覆层盖住，真实鼠标路径下只能用 关闭 / Esc 收起；smoke 的 `guide: header button closes the overlay again` 是程序化点击不可达路径（可接受，可注明）。
- 新 smoke 块留下的状态（b-role=reviewer / b-name=圆桌主编 / b-card=示例）在取消后仍在 DOM，但后面 `create bot` 块显式重设了它断言的所有字段（b-memory 未断言），无污染；两个表单与覆层在块尾都已 hidden。
- `rev66_cleanup.out`（21:16 删 8338 个 %TEMP% `musedesk-*` 目录）未写进 rev66 节；现在 %TEMP% 又有 116 个 `musedesk-*`，全部 21:44 生成 = rev66 `cargo test` 的 Rust 测试临时目录（rev65 已登记的既有缺口，不是 smoke 泄漏；`rev66_smoke.out` 无 `temp dir left behind`）。
- 第 0 步「审核 Bot 的回复必须带 VERDICT: 行」与第 6 步「没有 VERDICT 行 → 按通过处理」不矛盾（前者是对 Bot 的要求，后者是运行时兜底）。

## 核验通过（审议者实查）
- git：`git status --short` 仅 6 个 M；`git log --oneline -3` HEAD `2d42d68`；`git diff --stat` 6 files +530/-6；`git diff --check` rc=0；`git show HEAD:<f> | wc -c`：index 17,247 / app.js 82,434 / style.css 27,061 / ui_smoke 123,654（LF blob + 1,744 行 = CRLF 125,398），与文档 before 数字全部一致。
- 大小 / 行数 / sha / EOL（python 实测）：见「审议对象」逐项，与 VERIFICATION / README 完全一致。
- 行号实测：`index.html:159` = wb-guide-btn；`app.js:48/1899/1905/1909/2115/2178/2259/2263/2267/2275/2277/2284/2418` 全部命中文档所述内容；`style.css:1110` 注释、`:1292` P5 段。
- HTML：HTMLParser 解析 0 错误、无未闭合；132 个 id 无重复；`#wb-guide` 内 9 个 `<details>` / 9 个 `</details>`、仅 1 个 `open`（step 0）、`data-step` 0..8 顺序；位于 `#wb-preview`（:416）之前、`#workbench` 内。
- 语义对照：
  - `catalog.rs:39-60 label()`：InputText=任务输入、GroupChat=Bot 群聊（圆桌）、OutputFile=产出文件，与第 2 步三处中文名逐字一致；`default_config(GroupChat)`（:71-81）mode=round_robin / maxReworks=3 / maxTurns=12 / delegateBotIds=[] 与第 5 步一致。
  - `domain.rs:180/190/207`：InputText out:Text；GroupChat in task:Text/context:Text、out:Text、transcript:Json；OutputFile in content:Any —— 第 4 步两条边、第 7 步 out/transcript 端口都存在且类型相容。
  - `executor.rs:174/176` MAX_GROUP_REWORKS=4 / MAX_GROUP_TURNS=24；`:1470-1479` `.min(4)` / `.clamp(1,24)`，默认 3/12 —— 第 5 步硬顶/默认一致。
  - `executor.rs:1509-1522` `round_sequence`：每位成员一次、审核挪轮末；`:1538` 无审核 → `no_reviewer`；`:1461-1469` reworkFrom 默认第一位成员；`:1644-1677` PASS / REWORK / none→treated as pass + warning；`:1657-1661` `reworks > max_reworks` → `rounds_exhausted` + warning；`:1541-1543` `max_turns` + warning；`:1798-1811` `@mention` 优先；`:1799-1803` lead 的 `NEXT:` 仅主持；`:1812-1891` auto 决策 +1 次派发、失败/无选择退回轮转；`:1682-1790` `DELEGATE:` 匹配 id / 名字（忽略大小写）、新会话（只带委派任务，不带群聊记录）、+1 次派发、回复入 transcript；`parse_verdict:3281-3313` 接受 PASS / REWORK / 中文别名，最后一条识别行生效；`parse_delegate:3309-3333`；`group_turn_task:3442-3466` 给审核的 VERDICT 指令与给成员的 @ / DELEGATE 提示。
  - 派发：每次发言 1 次派发（turn 1 由节点自身派发付，turns>0 走 Fanout extra=1，`executor.rs:1551-1564`）；同账号串行 `account_turn_lock`（`bot_cmds.rs:1042-1080`）。
  - 第 0 步：`%APPDATA%\com.musedesk.rust\workspace\bots.json` = identifier（`tauri.conf.json:5`）+ `app_data_dir()`（`main.rs:662`）+ `workspace/bots.json`（`bot_cmds.rs:39-41`、`store.rs:47`）；后端有 `update_bot`（`bot_cmds.rs:110-117`）但 UI 只 create / delete（`renderBots` 只有 `delete_bot`）——「面板只能新建/删除」属实。
  - 第 1 步：`p-max` 默认 24（`index.html:131`）、`DEFAULT_MAX_DISPATCHES=24`（`projects.rs:18`）；brief 每次派发带上（`executor.rs:2728`）；第 3 步 input_text 无专用输入框、只有 `config（JSON 对象）`（`index.html:271`）与 `保存`（:274）；第 7 步产物 `*.md`（`store.rs:144、151-168`；`bot_cmds.rs:199`）。
- app.js 重构：`toggleBotForm` / `toggleProjectForm` 与旧内联逻辑逐句等价（开/关判定、清 error、开时 fill + focus；函数声明提升，监听调用在点击时发生）；`toggle` 捕获监听可用（不冒泡但走捕获阶段；smoke 手关第 2 步断言通过）；`syncGuideToggleAll`（任一合着→展开全部）无死角；`setGuide(true)` 复位 scrollTop；Escape 顺序 drag→guide→link；新代码无 innerHTML，全 textContent / value，无 XSS；旧 339 条覆盖路径未破坏（362 = 339 + 23 全过）。
- smoke：`ui_smoke.mjs:492-577` 内 `ok(` 计 23，全文件 `ok(` 计 362；`rev66_smoke.out` 末行 `362 passed, 0 failed, 362 total`，`^PASS guide:` 23 行，`FAIL` 0 行；23 条断言均非恒真（CF1–CF5 各自打红对应断言可证）；新块位于 sections 块之后、`create bot` 之前，结束时表单 / 覆层都 hidden，后续流程无污染。
- 对照实验：`rev66_cf.py` 5 条变异各只替换一处（`count != 1` 会 BAD SETUP，输出无 BAD SETUP），finally 还原原字节 + `os.utime` + 删 bak + sha 比较；`rev66_cf_run.out`：CF1 360/2、CF2 359/3、CF3 361/1、CF4 361/1、CF5 360/2，全 rc=1、预期断言在 FAIL 里，`restored identical: True d3174fac57c92b2a`（== 当前 app.js sha 前缀），与 VERIFICATION 表逐格一致；verify-shell 无 `app.js.rev66.bak`。
- cargo / 留档：`rev66_cargo_ws.out` 14 条 `test result:`，通过数合计 222（0+35+35+7+23+13+4+26+13+32+21+13+0+0）；`rev65_smoke_run.out` 三跑 339 passed / dirs 68→68；`shots-rev66/` 4 张 png 存在（wb_header 显示 7 按钮一行；guide_default 显示左侧栏可见 + 覆层盖住 workbench）；`rev66_build.log` 仅 cargo config 弃用 warning，`Finished release profile ... in 1m 26s`。
- dist：`sha256sum` 实测 `dist/MuseDesk/MuseDesk.exe` == `rust/target/release/musedesk-desktop.exe` = `5268cadf61eae75f…`（8,565,760 B）；`old-20261221` = `2c056005…`（8,562,176 B，仍在）；`README.txt` 4,161 B `3ae2b35e2c7fef5a…`，BOM `ef bb bf`、36 行全 CRLF、0 bare LF，末行 333 B（331 字节 + CRLF）→ 旧 3,828 B 对得上；zip 53,880,446 B `ac227d1b0ab1e4fc…`，5 成员 DEFLATE(8) / level 6、date_time (2026,12,21,21,55,0)、external_attr 0o644、create_system 0、`testzip()` None、成员 sha 与散装全等；tasklist 有 MuseDesk.exe PID 6264 在跑（另有 5 个），旧 exe 删不掉的说法与现状一致。
- 文档诚实性：已实测 / 未实测标注如实（smoke / cargo / CF / 截图 / 构建实跑；真壳未起、教程真壳外观未看、静态文案不随语义更新、不记展开状态、fill-bot 覆盖表单、`.old` 残留等都写进「仍成立的缺口」）。


### 审议后修复（rev66）

- **中 #1（第 4 步「每个输入端口只接一条线，重连会替换旧的」）→ 改文案（不动 `connectPorts` 语义）**：改为「同一输入端口可以连多条线，但只有最后连的那条生效；要换源先点旧线删掉（点线会弹确认）再连。」（`index.html` step 4）；smoke 关键词加 `只有最后连的那条生效`。
- **中 #2（第 6 步「暂停 / 取消 在两次发言之间生效」）→ 改文案**：「取消在两次发言之间生效（已经发出去的那次派发不会被打断）；暂停只在节点之间生效 —— 整场群聊跑完才停，运行中暂停按钮是灰的。」；smoke 关键词加 `整场群聊跑完才停`。
- **中 #3（第 6 步「右侧「事件」逐轮打印谁发了言、审核给了什么 VERDICT」）→ 改文案（不动 Rust）**：「右侧「事件」逐轮只打印 `round N · done (X chars)`，不带发言者名和 VERDICT；要看谁发了言、审核给了什么 VERDICT：看节点卡片上的输出预览、右侧「产物」里每轮的 `{节点}-r{轮}-t{次}-{BotId}-{尝试}.md`（委派带 `-del-`、决策带 `-dec-`），或项目目录 `state.json` 里的 `runs.<节点>.output`（verdict / rounds / reworks / warnings）。」；smoke 关键词加 `state.json`、`warnings`。
- **中 #4（侧栏折叠时第 0 / 1 步按钮打开的表单不可见）→ 改 2 行 JS + 4 条断言**：`toggleBotForm`（`app.js:2120`）`open` 分支加 `if (collapsedSections.bots) toggleSection("bots");`（`:2126`）；`toggleProjectForm`（`:2184`）加 `if (collapsedSections.projects) toggleSection("projects");`（`:2190`）。smoke 加 4 条：折叠 Bot 区 / 折叠项目区两条前置 + 「`guide-fill-bot` 展开折叠的 Bot 区（`#bots-sec-body` 无 `collapsed`、localStorage `bots` 不为 true、`getComputedStyle(#bot-form).display !== "none"`）」+「`guide-fill-project` 展开折叠的项目区且表单可见」（362 → **366**）；`rev66_cf.py` 加 CF6 / CF7 分别打红这两条。
- **低 #1（第 5 步「按发言次数算」）→ 改文案**：「最多发言轮次 1–24（默认 12，硬顶 24，按派发次数算：发言 / 委派 / 决策 Bot 各计 1 次）」；smoke 关键词加 `按派发次数算`。
- **低 #2（第 7 步 transcript 端口描述）→ 改文案**：「`transcript` 端口 = JSON 数组，每条是逐轮发言（`round` / `botId` / `name` / `role` / `kind` / `status` / `text`，审核条带 `verdict` / `reason`，委派条带 `delegatedBy`）；总的 `verdict` / `rounds` / `reworks` / `turns` / `warnings` 在 output 对象同级，不在 transcript 里。」
- **低 #3（覆层实际覆盖整个 `#workbench`）→ 改文档 + 加一句 UI 说明**：VERIFICATION / README 写「覆住整个工作台（头部 + 画布 + 右侧检查器 / 事件 / 产物）……要操作右侧先关教程」；`.guide-intro` 补「教程打开时盖住整个工作台（右侧检查器 / 事件 / 产物和 开始 都在下面）——要操作右侧先点「关闭」或按 Esc，左侧栏仍可点」。
- **低 #4（`ui_smoke.mjs` 的 `sleep(30)` 可能 flaky）→ 改断言**：`gSteps[2].open = false` 后轮询 `#wb-guide-toggle` 文案到「展开全部」（上限 50×10 ms，`gLabel` 变量），不再固定 30 ms。
- **低 #5（文档小差）→ 改文档**：`#wb-guide` div 写 `:287-414`（`:286` 注释、`:415` 空行）；`style.css` 段写 `:1110-1290`；第一版构建 `in 1m 26s`（墙钟 87 s）、最终构建 `in 1m 25s`。
- **NOTE → 顺手做**：第 0 步补「角色选 `reviewer` 只是个标签；真正生效的是第 5 步的「审核 Bot」」；`role="dialog"` 加 `aria-modal="true"`；`setGuide(true)` 时 `$("wb-guide-close").focus()`（`app.js:1905`）。
- **修复后重测**：`rev66_smoke2.out` **366 passed, 0 failed, 366 total / rc=0**（27 条 `PASS guide:`）；`rev66_cf_run.out` 7 条全 rc=1、预期断言在 FAIL 里（CF1 364/2、CF2 363/3、CF3 365/1、CF4 365/1、CF5 364/2、CF6 365/1、CF7 365/1），`restored identical: True 9da64830c4285baf`；截图 `rev66_shot.mjs` 重拍 4 张（`shots-rev66/`）；`cargo build --release --offline -p musedesk-desktop` **1m 25s / exit=0**（`rev66_build2.log`）；dist：`MuseDesk.exe` **8,566,784 B** `d021e4b446f952c7…`、`README.txt` 4,161 B `19e616137a12b9af…`、zip **53,881,841 B** `2f0163f7af7857ca…`（`rev66_dist.out`，成员 sha 与散装全等）。
- **复审状态**：本轮未再起第二轮独立只读复审 —— 9 条修复全部照审议者逐条给出的建议原文落地（含它给的文案句子与两行 JS 片段），改完的重测数字见上；如需第三方复核，可对最终哈希另起只读 sub-agent 再审一次。
- **最终落定哈希**：`index.html` 28,355 B / 434 行 / LF / `652de636500888ae…`；`app.js` 84,936 B / 2,472 行 / LF / `9da64830c4285baf…`；`style.css` 30,082 B / 1,746 行 / LF / `6ca898a0169dcdb3…`；`ui_smoke.mjs` 131,127 B / 1,856 行 / CRLF 0 bare LF / `f0da95976dbc3385…`；`VERIFICATION.md` CRLF 0 bare LF；`rust/README.md` 207,892 B / 2,060 行 / CRLF 0 bare LF。


## rev67：P8.47 「聊天」页签做进面板（第五十四轮，UI 轮）审议

- 审议者：独立只读 sub-agent `reviewer-rev67`（第 1 轮）、`reviewer-rev67-r2`（第 2 轮复审）、`reviewer-rev67-r3`（第 3 轮复核）；全文留档 `verify-shell/rev67_review.md`
- 对象：工作区 7 个未提交文件（HEAD `db61f08`）：
  - `rust/apps/desktop/ui/index.html` 38,726 B / 541 行 / LF / sha256 `4d6b2c3b41e33e57…`
  - `rust/apps/desktop/ui/app.js` 110,107 B / 3,160 行 / LF / sha256 `be52efb70838db9c…`
  - `rust/apps/desktop/ui/style.css` 41,737 B / 2,425 行 / LF / sha256 `e1223207ac85bb4a…`
  - `rust/scripts/ui_smoke.mjs` 163,611 B / 2,418 行 / CRLF 0 bare LF / sha256 `e48d6d995ac40e64…`
  - `rust/apps/desktop/src/main.rs` 27,677 B / 745 行 / CRLF / sha256 `e0de2efe736c4c43…`
  - `VERIFICATION.md` 579,842 B / 3,046 行 / CRLF 0 bare LF；`rust/README.md` 213,872 B / 2,062 行 / CRLF 0 bare LF / sha256 `7c92616f773ced76…`
- 第 1 轮结论：**VERDICT: REVISIONS_REQUIRED**（高 1 / 中 6 / 低 5 + NOTE 1）
- 第 2 轮复审结论：**VERDICT: PASS_WITH_NOTES**（12/12 修好，无高 / 中回归；4 条 LOW）
- 第 3 轮复核结论：**VERDICT: PASS**（4 条 LOW 全 yes，新断言非恒真，CF17 / CF18 为单点变异；无新缺陷）

### 第 1 轮发现（12 条 + 1 NOTE，摘要）

1. 高 — `enterChat` / `switchTab` / `activate` 每个 `await` 后不重查 `wb.tab === "chat"`（快速切页签会在错误页签上 `accounts_set_visible(false)` + `chatPollStart()`）。
2. 中 — `chatSync` 无账号校验 / 序号（改绑后旧回包写到新账号名下）。
3. 中 — `activate_account` 会 `win.show() + set_focus()`（聊天页绑账号时账号 WebView 闪一下并抢焦点）。
4. 中 — `renderChat()` 每 4 s 整块重建 stream / sub / side（滚动、选区、焦点、`aria-live` 全丢）。
5. 中 — `#chat-page` 绕过 `switchTab`（`leaveChat()` 不执行、interval 泄漏、不发 `accounts_set_visible(true)`）。
6. 中 — 样式硬编码色（`.chat-banner.err` `#f7dfd8` / `#7c2d1c`、`.chat-send` / `.chat-avatar` `#fff`）。
7. 中 — smoke 断言恒真 / 未判空（`accounts_set_visible(false)` 用 `some`；`pop().args` 未判空）。
8. 中 — 弱断言（概览 tab 只查静态标题；守护 tab 的「静音」是固定标签）。
9. 低 — 缺测（离开页签定时器、`#chat-page`、notes / notify rail、零账号、绑定账号被删、extract 抛错、4 s 轮询、草稿 / 搜索框保留；`db.theater.waits / injects / extracts` 只写不读）。
10. 低 — 文档写截图「1280×820」，实际 PNG 视口 1254×720。
11. 低 — 样式清单写过头（缺 `:active` / `:disabled`、网格混 2/5/6/10/14px、漏头像 4px 环阴影）。
12. 低 — 状态 / a11y 残留（`toast` 从不清；导出失败显示成绿色 ok；发送失败让资料栏「同步失败」；Escape 不清 query；rail 跨页签保留；被删账号不重绑；缺 `aria-selected` / `aria-controls` / `role="tabpanel"` / `aria-label`）。
- NOTE — 真壳 `theater_cmds::activate_window` 在 Bot 步骤 / `broadcast_prompt` 时仍 `win.show() + set_focus()`，后台项目一跑会把账号窗口弹到聊天面板上（本轮未改，写进已知缺口）。

### 第 2 轮复审（`reviewer-rev67-r2`）：VERDICT: PASS_WITH_NOTES

逐条 12/12 yes（evidence 见 `verify-shell/rev67_review.md` 第 2 轮全文）；实测 `node rust/scripts/ui_smoke.mjs` 430/0（64 条 chat，跑两次一致）、5 个文件 sha256 / 大小与文档一致、`rev67_cf_run2.out` 16 条全 rc=1 预期命中、`restored identical: True ba1bdd07405312e2`、exe 8,587,776 B `e8403c34a7672186…`、cargo test 222/0、release 1m 18s。

新发现（4 条 LOW，均为小改）：

- 低（`activate()` 的 chat 分支清了 `chat.query` 没清 `#chat-search` 输入框）。
- 低（`enterChat()` 重新绑定时不清 `chat.messages`：在别的页签时绑定账号被删，回来会挂着旧账号气泡直到新 extract 回来）。
- 低（文档称 `db.theater.waits / injects / extracts / newSide` 全被断言读取，`waits` / `injects` 仍只写）。
- 低（`style.css` 段头称纯 4px 网格，实际有 14px / 5px 光学微调）。

NOTE（不改，写进已知缺口）：成功 4 s 轮询会清掉发送 / 导出失败的红横幅；`chatSend` / `chatFill` 在 `await theater_wait_composer` 之前取 `acc.id`，没有 `sameBinding()` 守卫。

### 第 3 轮复核（`reviewer-rev67-r3`）：VERDICT: PASS

| 发现 | 已修 | 证据 |
|---|---|---|
| 1 `activate()` 不清 `#chat-search` | yes | `app.js:535-536` `chat.query = ""; $("chat-search").value = "";`（`#chat-search` 是静态 DOM，之前确实保留旧文本） |
| 2 `enterChat()` 改绑不清 `chat.messages` | yes | `app.js:2520` `const prevBinding = chat.accountId;` 在 `pickChatAccount()`（2521）之前；`2533` `if (chat.accountId !== prevBinding) chat.messages = [];` 在 `renderChat()`（2534）/ `chatSync()`（2551）之前 |
| 3 `waits` / `injects` 文档过头 | yes | `VERIFICATION.md` 第 9 条改准；`ui_smoke.mjs` 里 `theater.waits` / `.injects` 只在 push 处（348、352）出现 |
| 4 `style.css` 网格措辞 | yes | `style.css:1750-1756` 写明 14px 横向内边距与 `1px 5px` 行内 code；实际规则 `:1966` / `:2008` / `:2066` / `:2073` |

- 新断言非恒真：`chat: a card re-bind clears the search query + box`（`ui_smoke.mjs:2226-2237`）、`chat: re-entering after the bound account vanished clears the old bubbles before the new extract lands`（`:2255-2271`）；CF17（`rev67_cf.py:132`）只匹配 `activate()` 的 4 空格块（Escape 块是 6 空格），CF18（`:138`）只关那一行。
- 实测：smoke `432 passed, 0 failed, 432 total`（66 条 `chat:`，`^FAIL` 0）；`rev67_cf_run3.out` 18 条全 rc=1 预期命中、`restored identical: True be52efb70838db9c`；5 个 sha256 / 大小与文档一致；`VERIFICATION.md` 579,842 B / 3,046 行 / CRLF 0 bare LF 无 BOM；`rust/README.md` 213,757 B / 2,062 行 / CRLF 0 bare LF 无 BOM；`git status --short` 7 个 `M` 无未跟踪。
- 新问题（低，非阻断）：README 对 `style.css` 的摘要未提 14px / 5px 微调（复核后已补：README 213,872 B / `7c92616f773ced76…`）；`activate()` 改绑后 `chat.rail` 留在原 rail（既有行为）；两条新断言依赖时间窗（800 ms / 150×20 ms / 200×10 ms，跑两次均过）。

### 审议后修复（rev67）

- 第 1 轮 12 条 + NOTE 处置见 `VERIFICATION.md`「审议后修复（rev67 第 1 轮独立审议 12 条 + 1 NOTE）」逐条；第 2 轮 4 条 LOW 处置见同文件「审议后修复（rev67 第 2 轮独立复审：PASS_WITH_NOTES，4 条 LOW 全修）」。
- 修复后重测：`rev67_smoke4.out` **432 passed, 0 failed, 432 total**（66 条 chat）；`rev67_cf_run3.out` 18 条全 rc=1、预期断言命中、`restored identical: True be52efb70838db9c`；截图重拍 5 张（尺寸与布局数字不变）；`cargo test --workspace --offline` 222/0；`cargo build --release --offline -p musedesk-desktop` 1m 18s → exe 8,587,776 B `e8403c34a7672186…`；`git diff --check` rc=0。
- 最终落定哈希：`index.html` 38,726 B / 541 行 / LF / `4d6b2c3b41e33e57…`；`app.js` 110,107 B / 3,160 行 / LF / `be52efb70838db9c…`；`style.css` 41,737 B / 2,425 行 / LF / `e1223207ac85bb4a…`；`ui_smoke.mjs` 163,611 B / 2,418 行 / CRLF 0 bare LF / `e48d6d995ac40e64…`；`main.rs` 27,677 B / 745 行 / CRLF / `e0de2efe736c4c43…`；`VERIFICATION.md` 579,842 B / 3,046 行 / CRLF 0 bare LF；`rust/README.md` 213,872 B / 2,062 行 / CRLF 0 bare LF / `7c92616f773ced76…`。


## rev67 follow-up：真壳写路径验收（只填 / 发送 / 新旁聊 / 导出）文档回填审议

- 审议者：独立只读 sub-agent `reviewer-rev67w`（第 1 轮 + 第 2 轮增量复核）；全文留档 `verify-shell/rev67w_review.md`
- 对象：工作区 2 个纯文档文件（HEAD `01a7bc6`，无代码改动 → 免对照实验）：`VERIFICATION.md` 590,441 B / 3,069 行 / CRLF 0 bare LF / sha256 `984b8251eda0013b…`；`rust/README.md` 218,509 B / 2,062 行 / CRLF 0 bare LF / sha256 `b9946fddc57480ad…`
- 第 1 轮结论：**VERDICT: REVISIONS_REQUIRED**（6 中 / 4 低：真站 DOM 坐标 / 面板文本 / `composeAll=0` 无落盘证据、`_tmp_focus.mjs` 的 before false 无落盘、`面板开→关→开` 未观察、`25 s 窗口` 措辞过头、`NEW_SIDE_CHAT_SCRIPT` 与生成器归因错且漏 `IS_EMPTY_NEW_SIDE_CHAT_SCRIPT`、rc / PID 无落盘产物、顶层 diff 措辞、rev-1 断言属推断、前台假设、README 陈旧 `Not verified` 句）
- 第 2 轮结论：**VERDICT: PASS**（10 条全修，无新无依据 / 矛盾说法；2 条非阻断小注：`taskkill` rc 与收尾 `tasklist` 属 console-only 观察；`_tmp_focus.mjs` before false 仍叙述但已标未落盘、不作证据）

## rev67 follow-up #2：新旁聊脚本修复（theater.rs NEW_SIDE_CHAT_SCRIPT + p2_parity 测试）审议

- 审议者：独立只读 sub-agent `reviewer-rev67w2`（第 1 轮 + 第 2 轮增量复核）；全文留档 `verify-shell/rev67w2_review.md`（第 2 轮含独立审议标记）
- 对象：工作区 4 个文件（HEAD `f1f0220`）：代码 `rust/crates/musedesk-runtime/src/theater.rs` 9,983 B / sha256 `e1ea0370696b5a2e…`（`NEW_SIDE_CHAT_SCRIPT` 改为 legacy compose → 旁聊面板「新旁聊 / New side chat」入口 → trigger）；测试 `rust/crates/musedesk-runtime/tests/p2_parity.rs` 24,463 B / `2380278ea6b3815a…`（新增 `new_side_chat_script_finds_the_panel_entry`，8 条断言）；文档 `VERIFICATION.md` 597,098 B / 3,078 行 / CRLF 0 bare LF / `93fb86d8174f205f…`；`rust/README.md` 222,082 B / 2,062 行 / CRLF 0 bare LF / `87ac88308ca1b457…`
- 对照实验：`verify-shell/rev67w2_cf.out` — 回退 `theater.rs` 到 HEAD 后 `p2_parity.rs:67:5` 断言 `hatch-side-chats-panel-content` 失败（rc=101，`0 passed; 1 failed; 23 filtered out`），还原后 24 passed
- 第 1 轮结论：**VERDICT: REVISIONS_REQUIRED**（1 中 / 7 低：文档 testid 数 35→实为 31、构建「1m 16s」无落盘 log、`taskkill` rc 无落盘、面板可见入口未渲染 → `'none'` 首次即 false 且面板留开、TreeWalker 同名文本理论误点、测试抓不到重排回归、「7→0」是终态、Electron `clickNewSideChat` 同样无面板分支）
- 第 2 轮结论：**VERDICT: PASS**（8 条全修，仅改两份文档、代码未动；新哈希 `VERIFICATION.md` 597,098 B `93fb86d8174f205f…`、`rust/README.md` 222,082 B `87ac88308ca1b457…`）
- 证据落盘：`verify-shell/rev67w2_probe.mjs/.out`、`rev67w2_verify.mjs/.out`（10 PASS）、`rev67w2_cargo_test.out`（223 passed）、`rev67w2_cf.out`、`rev67w2_dist.py/.out`、`rev67w2_docfix.py`、`shots-rev67/real_write_newside_ok.png` 149,344 B

## rev67 follow-up #3：新旁聊守卫 / pending 重试 / 失败红条 / Electron 面板分支审议

- 审议者：独立只读 sub-agent `reviewer-rev67w3`（第 1 轮 + 第 2 轮文档增量复核）；全文留档 `verify-shell/rev67w3_review.md`（含独立审议标记）
- 对象（HEAD `5b56321` 之上的 8 个文件）：`electron/theater.ts` 44,256 B `725850d18589800e…`（`NEW_SIDE_CHAT_ENTRY_SCRIPT` + `getNewSideChatEntryCenter` + `clickNewSideChat` 面板分支）；`rust/crates/musedesk-runtime/src/theater.rs` 10,475 B `d4f7865dedbed335…`（`'pending'`）；`rust/crates/musedesk-runtime/tests/p2_parity.rs` 25,663 B `28af5c352616b4f7…`（pending + 顺序断言）；`rust/apps/desktop/src/theater_cmds.rs` 25,739 B `f7f4013095426164…`（空新旁聊守卫 + `SIDE_CHAT_PENDING_MS`/`SIDE_CHAT_MAX_ATTEMPTS` + 新测试）；`rust/apps/desktop/ui/app.js` 110,468 B `5c31926d209490da…`（失败不跑 `chatSync`）；`rust/scripts/ui_smoke.mjs` 164,809 B `0b968fdf57435127…`（`failNewSide` + 1 断言，432→433）；`VERIFICATION.md` 606,874 B / 3,100 行 / CRLF 0 bare LF / `6e76d487b9f90f46…`；`rust/README.md` 225,432 B `bfb788c4802715c3…`
- 对照实验：`verify-shell/rev67w3_cf.py` → `rev67w3_cf.out`，CF1 `'pending'`→`'none'`（p2_parity rc=101）、CF2 面板分支挪到 trigger 之后（p2_parity rc=101）、CF3 删守卫（musedesk-desktop 测试 rc=101）、CF4 `app.js` 回 HEAD（ui_smoke rc=1）、CF5 `electron/theater.ts` 回 HEAD（node 测试 rc=1），还原后 sha 与改前一致
- 其他证据：`rev67w3_cargo_test.out`（224 passed / 0 failed，`7293c7f5a5ff8ee2…`）、`rev67w3_smoke.out`（433 passed，`30dc212a8585c3f4…`）、`rev67w3_electron_entry_test.mjs/.out`（13 条 ALL PASS）、`rev67w3_build.log`（`980193b1b82b976a…`）→ exe 8,600,064 B `77a75457…`、`rev67w3_dist.out`（zip 53,896,884 B `75fba20d…`）、`rev67w3_verify.out`（真壳 12 条 ALL PASS，`0626c552d97e4ff0…`）、`rev67w3_close.out`、`rev67w3_post.out`、`rev67w3_tasklist_after.out`、截图 `shots-rev67/real_write_newside_guard_ok.png` 54,061 B
- 第 1 轮结论：**VERDICT: PASS**（无阻断项；7 条非阻断 LOW：build rc/elapsed 未落盘、tasklist 无落盘、假 DOM 的 BUTTON 外框为合成坐标、缺口末条漏「新旁聊」、smoke 断言约 2–3% 偶发窗口、`has_reply` trim 差异、CF4/CF5 属整文件回退）
- 第 2 轮结论：**VERDICT: PASS**（7 条 LOW 已改入文档；新增 `rev67w3_tasklist_after.out` 61 B `30ef4b0ff3e08a68…`；代码哈希未变；仍留 2 条非阻断小注：tasklist 文件是两行摘要而非原始输出、README 的 `rc=0` 未带 caveat）

## rev67 follow-up #4：Electron `clickNewSideChat` 真站修复审议（暂存 Electron 40.9.3 app）

- 审议者：独立只读 sub-agent `rev67w4-reviewer`（3 轮：第 1 轮全文审议 PASS + 第 2 轮文档增量复核 FAIL 1 条 + 第 3 轮归因修正复核 PASS）；全文留档 `verify-shell/rev67w4_review.md`（首行 `VERDICT: PASS` + 独立审议标记）
- 对象（HEAD `1812fc9` 之上 3 个文件）：`electron/theater.ts` 45,303 B `5a2f2a988f5d7f56…`（`SIDE_CHAT_PANEL_WAIT_MS` / `SIDE_CHAT_POLL_MS` / `SIDE_CHAT_PANEL_VISIBLE_SCRIPT` / `isSideChatPanelOpen` / `clickPanelNewSideChat` + 重写 `clickNewSideChat` 尾部）；`VERIFICATION.md` 613,123 B / CRLF 0 lone-LF / `045429cbbb4ede42…`；`rust/README.md` 227,091 B `6074d1b94b81f09a…`
- 真站验证（暂存 app，非正式构建）：`rev67w4_run1.out`（12:25:39，4×150 ms 版，ALL PASS，dtA 1259 / 970 ms）、`rev67w4_run2.out`（12:26:43，中间版，5 FAILED：admin A 2,417 ms 命中「主聊天 / 旁聊」切换面板、D 99 ms 立即 false）、`rev67w4_run3.out`（12:28:29，最终版 ALL PASS）、`rev67w4_run4.out`（12:29:14，最终版 1 FAILED：admin B 守卫读异步头部瞬时未命中，页面仍 `/thread/new` 0 气泡）；bundle 12:27:45 重建为最终版，独立 esbuild 重打只差 13 B 路径注释
- 测试 / 对照实验：`rev67w3_electron_entry_test.mjs` 8,995 B `1878131c0ffd2352…` 静态段重写为 16 条 → `rev67w4_electron_entry_test.out` 1,227 B `98502c336c87dd0d…`（`RESULT ALL PASS 16 passed 0 failed`）；`rev67w4_cf.py` → `rev67w4_cf.out` CF1（整文件回 HEAD）/ CF2（前置判断挪到 trigger 之后）/ CF3（删 compose 检查）/ CF4（2000→600 ms）全 `named_fail=True restored_identical=True`，还原后 45,303 B `5a2f2a988f5d7f56`
- 其他证据：`rev67w4_check.out`（strip-types rc=0，0 B）、`rev67w4_post.out`（真实 `%APPDATA%/muse-desk` 13,278 文件 627,997,122 B identical；无 electron.exe 残留）、截图 `shots-rev67/electron_newside_{admin_huan1,dwen_haha}_{a_trigger_path,c_panel_open_path,d_wide}.png`
- 第 1 轮结论：**VERDICT: PASS**（无阻塞；3 条文档层 LOW：漏记 `rev67w4_run2.out`、README 仍留 `is source-only …` 与 #4 句矛盾、469 文件计数无 `.out` 落盘）
- 第 2 轮结论：**VERDICT: FAIL**（1 条：run2 版本归因「重写前 4×150 ms 版」与 2,417 ms / dwen D 111 ms 矛盾；①②④ 与 CRLF 通过）
- 第 3 轮结论：**VERDICT: PASS**（run2 归因改为「中间版：2 s deadline 只轮询入口 + 前置判断只看入口」，run1 归为 4×150 ms 版当次全过、run3/run4 为最终版，与 run1–run4.out / probe2.out 一致；另按第 3 轮非阻塞措辞把「三次成功运行」改为「三次运行（run1 / run3 全过，run4 为 1 FAILED）」并标注中间版为推断）
- 仍保留的诚实缺口：未重打包 Electron 正式构建（仓库无 node_modules）；宽布局头部是角色 chip 故 `IS_EMPTY_NEW_SIDE_CHAT_SCRIPT` 在宽布局恒为 false；run4 的 B 步守卫瞬时命中失败；`electron/theater.ts` 注释仍写 `comes in two shapes`（未改）

## rev67 follow-up #5：Rust `open_new_side_chat` 对齐 Electron 2 s / 150 ms 轮询 + `/thread/new`「正在预热」chip 修复审议

- 审议者：独立只读 sub-agent `reviewer-rev67w5`（第 1 轮全文审议 PASS + 第 2 轮文档增量复核 PASS）；全文留档 `verify-shell/rev67w5_review.md`（25,179 B `822d43eaed28d8cc…`，首行 `VERDICT: PASS` + 独立审议标记）
- 对象（HEAD `6e5317d` 之上 5 个代码文件 + 2 个文档）：`electron/theater.ts` 45,316 B `fd79975db647175c…`（`HEADER_CHIP_RE` 加 `|正在预热`）；`rust/apps/desktop/src/theater_cmds.rs` 28,453 B `3f34fa0bb68a994d…`（`SIDE_CHAT_PANEL_WAIT_MS = 2_000` / `SIDE_CHAT_POLL_MS = 150`、`open_new_side_chat` 的 `loop` + `clicked_trigger` + `deadline: Option<tokio::time::Instant>`、重写测试）；`rust/crates/musedesk-runtime/src/theater.rs` 10,511 B `588488c360ebad27…`（仅 `NEW_SIDE_CHAT_SCRIPT` 文档注释）；`rust/crates/musedesk-runtime/src/theater_scripts.rs` 28,926 B `3b3cab3ca3f79628…`（`gen_theater_scripts.py` 重新生成，独立重跑逐字节一致）；`rust/crates/musedesk-runtime/tests/p2_parity.rs` 26,244 B `6bdfc8e1c989ee1e…`（两处断言）；`VERIFICATION.md` 622,641 B / CRLF 0 lone-LF / `9ee15c21f808ec62…`；`rust/README.md` 229,834 B / CRLF 0 lone-LF / `2c8a3d39155b793c…`
- 真壳验证（dist exe 8,578,048 B `92b1d21b2cb41769…`）：`rev67w5_verify.mjs` 16,479 B `13020f2a4b6ce5d2…` → `rev67w5_verify.out` 3,659 B `24b2405521376078…` **ALL PASS**（主 CDP 63381 / muse-B 账号窗 59543）：muse-B 聊天页签 extract 7 条（`syncedAt=1797916321177`）→ `theater_new_side_chat` true 507 ms → `/thread/new` 头部「新旁聊」、0 气泡、composer 在、面板关、trigger 消失 → `/thread/new` 上再调一次 true（守卫）→ 第二次 `#chat-new` `syncedAt=1797916321953`、无红条、仍 `/thread/new` 0 气泡；截图 `shots-rev67/real_write_newside_guard_ok.png` 54,073 B；`rev67w5_close.out` 959 B `31e3ffbf0888eca9…`（`taskkill /PID 104284 /T /F` rc=0，13 行终止记录含根 PID）；`rev67w5_post.out` 463 B `88dc90e9a49849d9…`（accounts.json 还原 863 B `ffc1f1f1f641c2ae…`，顶层 0/0/0，bots.json 未动，cache 51/8/8，快照 3,280/3,280）
- 真站缺陷：`/thread/new` 预热 chip `"haha\n正在预热"`（`rev67w5_probe3.out` 343 B `fbb26275f277c0e5…`：先睡 300 ms 再采样，采样 7–10 ≈ 2.4–3.3 s 命中，采样 6 ≈ 2.1 s 与第 11 个 ≈ 3.6 s 为 null）被 Tier 2 当助手回复（`rev67w5_probe5_before.out` 399 B `3515f8aa1f1067d7…`：`pick=1`、DIV 112×98 @296,12、`pe=true`）→ 守卫 false；`HEADER_CHIP_RE` 加 `|正在预热` 后 `rev67w5_probe5.out` 394 B `13d157db7f85f8f3…` 无命中
- 测试 / 对照实验：`rev67w5_cargo_test.out` 18,002 B `c320b4561701e853…` 14 个测试二进制合计 224 passed / 0 failed；`rev67w5_build.log` 441 B `1ff7d444a3efedc0…`（`Finished release profile [optimized] target(s) in 1m 35s`，rc=0 与 95.8 s 是命令回显）；`rev67w5_dist.py` 2,365 B `ad55ba1ae9ae74f8…` → `rev67w5_dist.out` 610 B `d2cffaa5bf07e795…`（dist exe 8,578,048 B、README.txt 4,931 B `32d64fd88f10459e…`、zip 53,889,489 B `d63a76be406b1ee9…`）；`rev67w5_cf.py` 4,287 B `ebe7b2c56a5b5257…` → `rev67w5_cf.out` 2,705 B `3c85793e6da4f81b…` CF1–CF5 全 `named_fail=True restored_identical=True`
- 第 1 轮结论：**VERDICT: PASS**（无阻塞；6 条非阻塞 LOW：预热窗口按 300 ms 步长应为 ~2.1–3.6 s、close.out 13 行含根 PID 而非 14 个子进程、测试未钉 `&&` 与 `get_or_insert_with`/`Option<Instant>`、cf.out 对 CF2/3/5 不带 panic 文本且 588/609 是变异后行号、221.1 s/`d41c435a…` 与 2,516 ms 及两处 rc=0 不可复核（已披露覆盖/未落盘）、既有 Rust `'none'` 早退与无 `isSideChatPanelOpen` 前置分支）
- 第 2 轮结论：**VERDICT: PASS**（`rev67w5_docfix2.py` 4,977 B `b04a04857f95696e…` → `rev67w5_docfix2.out` 154 B `6e6953d2a2b51274…`，6 条 LOW 全部闭合；5 个代码文件 sha 与第 1 轮一致；`VERIFICATION.md` 622,641 B `9ee15c21f808ec62…`、`rust/README.md` 229,834 B `2c8a3d39155b793c…` 均 CRLF lone-LF=0；`git diff --check` rc=0；无新 LOW）
- 仍保留的诚实缺口：未重打包 Electron 正式构建（仓库无 node_modules）；「主聊天 / 旁聊」切换面板形态两侧都不点「旁聊」tab（2 s 超时 false）；Rust 轮询中途面板消失会 `'none'` 早退；`electron/theater.ts` 面板注释仍写 `comes in two shapes`

## rev67 follow-up #6：新旁聊「主聊天 / 旁聊」切换面板两侧补全审议（Rust + Electron 源）

- 审计者：独立只读 sub-agent `reviewer-rev67w6`（第 1 轮全文审议 **VERDICT: FAIL**：2 条阻塞 + 7 条 LOW；第 2 轮复核 **VERDICT: PASS**，2 条阻塞闭合）；全文留档 `verify-shell/rev67w6_review.md`（28,911 B `ae515139179916a3…`，首行 `VERDICT: PASS` + 单独一行 `<!-- reviewed-by: independent-subagent -->`），第 1 轮原文快照 `verify-shell/rev67w6_review_round1.md`（18,721 B `2604b347ce32a9f1…`）
- 对象（HEAD `4f78646` 之上 5 个代码文件 + 2 个文档，`git diff --stat` 5 files +120/-3 之后 docfix2 使文档净增更多）：`rust/crates/musedesk-runtime/src/theater.rs` 12,067 B，LF，sha256 前缀 `c08670f6960eb4d3`（`clickSideTab()` 要求主聊天 + 旁聊两个 tab 同时可见、`dataset.museSideTab` 只点一次、面板分支与 document-wide 两处调用）；`electron/theater.ts` 47,638 B，CRLF，`58a8a50454a52870`（`SIDE_CHAT_SWITCHER_TAB_SCRIPT` + `getSideChatSwitcherTabCenter` + `clickPanelNewSideChat` 的 `tabClicked`）；`rust/crates/musedesk-runtime/tests/p2_parity.rs` 27,555 B，LF，`ed1fbd2738d83a81`（追加顺序断言）；`VERIFICATION.md` 633,203 B `82c4d399d61a4f32`（CRLF 3,132 / lone-LF 0）；`rust/README.md` 233,220 B `977d3ff07ef3a96a`（CRLF 2,062 / lone-LF 0）；`rust/apps/desktop/src/theater_cmds.rs` 未改 28,453 B `3f34fa0bb68a994d`
- 真壳复验（dist exe 8,579,072 B `2edc3e1f3c3a0687dcd595337eb18957730b8168c226c58498aa78d8c39e787b`；旧 exe 8,578,560 B `6c5fcb93…` 已被覆盖，哈希出自构建回显、盘上不可复核）：mock（`rev67w6_mock_switcher.py` 2,866 B `abcf8304e785a541…`，面板带 `hatch-side-chats-panel-content`，mock2 因此走 Rust 面板分支）→ `rev67w6_mock.mjs` 4,215 B `6a47a061a4243c07…` → `rev67w6_mock2.out` 676 B `87733840ea232861…` **ALL PASS**：`theater_new_side_chat` 779 ms true、log `["trigger","tab","entry"]`（旧 exe 首跑 `rev67w6_mock.out` 是 FAIL：`["trigger","tab","tab","entry"]`，修 `dataset.museSideTab` 后重跑）；live `rev67w6_verify.mjs` 15,896 B `5ede9bdcba36d800…` → `rev67w6_verify.out` 3,405 B `ae9217b776156ee7…` **ALL PASS**（主 CDP 50492 / muse-B 账号窗 55828；extract 7 条 `syncedAt=1797918592714` → 首调 true 1,175 ms、随后 256 ms settle 到 `/thread/new`、头部「新旁聊」@140,20、0 气泡、composer 在、面板关、trigger 消失 → `/thread/new` 上再调 true → 第二次 `#chat-new` `syncedAt=1797918594263`、无红条、仍 `/thread/new` 0 气泡 → 截图 `shots-rev67/real_write_newside_guard_ok.png` 54,073 B）；收尾 `rev67w6_close2.out` 991 B `e3e1d697eacc0bb1…`（`taskkill /PID 35076 /T /F` rc=0，13 行含根 PID 35076，`musedesk left: 0`）、`rev67w6_post2.out` 464 B `9513d744c1baf836…`（`accounts.json` 还原 863 B `ffc1f1f1f641c2ae…`，除它外顶层 0/0/0，`workspace/bots.json` 1,231 B `568cf18906e3d988…` 未动，cache 48/11/7，快照 3,291/3,295）、`rev67w6_launch2.out` 21 B `7b55d7926380995c…`（`musedesk exited rc=1` 是 taskkill 强杀后 launcher 回显）
- 测试 / 对照实验：`rev67w6_rust_script_test.mjs` 12 passed、`rev67w6_electron_tab_test.mjs` 11 passed、当前 `rev67w3_electron_entry_test.mjs`（8,995 B `1878131c0ffd2352…`）重跑 → `rev67w6_entry_test.out` 1,227 B `98502c336c87dd0d…` **16 passed**（与 `rev67w4_electron_entry_test.out` 逐字节一致）；`rev67w6_cf.py` 4,671 B `00787f4dd43079ac…` → `rev67w6_cf.out` 1,614 B `4dde92d7d889774b…` CF1–CF5 全 `named_fail=True restored_identical=True`；`rev67w6_cargo_test.out` 18,096 B `f67ae809588cc5b9…` 224 passed / 0 failed；`rev67w6_build.log` 441 B `51435779fc921091…`（`Finished \`release\` profile [optimized] target(s) in 1m 38s`）
- 第 1 轮结论：**VERDICT: FAIL**（2 条阻塞：① w6 文档把 16 条 Electron 入口测试的输出误引成 `rev67w3_electron_entry_test.out` 925 B `badf2181480d0664…`，那是 w3 的 13 条版本（w4 重写为 16 条时输出在 `rev67w4_electron_entry_test.out`）；② 文档断言「live 那次 trigger 打开的是常规旁聊列表、切换面板分支没被 live 走到」，但 `rev67w6_verify.mjs` 的 `invForm` 默认就是 `side-chats list`、只在首调非 true 时探测 `hasTabs`，`rev67w6_verify.out` 对两种形态输出相同，属未验证断言；另有 7 条 LOW：`find` 首匹配 / 线程名「旁聊」排前、mock 带 testid 致 document-wide 仅假 DOM 覆盖、`rev67w6_verify.mjs:210` 死断言（`if (inv !== true)` 内断言 `inv === true`）、Electron `isSideChatPanelOpen` 在切换面板下可能 toggle、`rev67w6_launch2.out` rc=1 未解释、旧 exe 哈希不可复核、两处测试小缺口）
- 第 2 轮结论：**VERDICT: PASS**（`rev67w6_docfix2.py` 6,285 B `6017186988971830…` → `rev67w6_docfix2.out` 515 B `8ba092c85b83bcb4…`；2 条阻塞闭合——改引 `rev67w6_entry_test.out` 16 passed 并披露误引；`VERIFICATION.md:3103` / `:3110` 与 `rust/README.md:1891` 改为「live 只证实 true 1,175 ms，`invForm` 默认 / 只在非 true 探测 `hasTabs`，不能判断面板形态；切换面板分支的实证只有 mock 与假 DOM」，并把 mock 面板分支、`find` 首匹配、Electron `isSideChatPanelOpen`、launch2 rc=1 写进缺口条；三个代码文件 sha 与第 1 轮一致；`git diff --check` rc=0）
- 仍留 LOW（非阻塞，8 条）：`find` 首匹配 / 排前「旁聊」线程按钮（源码注释这两处为绝对措辞，未改；文档 :3110 已记）；mock 带 `hatch-side-chats-panel-content`（document-wide 调用仅假 DOM 覆盖、真站切换面板 testid 未观测）；`rev67w6_verify.mjs:210` 死断言（归档脚本未改）；Electron `isSideChatPanelOpen` 对不带该 testid 的切换面板可能 toggle 掉（文档已记）；`launch2.out` rc=1 的解释属间接佐证（launcher 命令本身未归档）；旧 exe 8,578,560 B `6c5fcb93…` 哈希盘上已覆盖不可复核；两处测试小缺口（Rust 隐藏 tabs `panel:true` 不覆盖 document-wide 路径、Electron「主聊天 + 旁聊线程」共存 / document-wide 排序无 CF）；「1,175 ms 内落到 `/thread/new`」严格应为「1,175 ms true、随后 256 ms settle」

## rev67 follow-up #6 → w7 补救（2026-12-22，VERIFICATION.md 642,785 → 643,058 B）：Electron 40.9.3 真站旁聊面板「线程行 + H3 小节头」两侧 tab 过滤守卫
- 改动：`electron/theater.ts` 47,638 → 48,262 B `d21fbc3d363fc51c…`、`rust/crates/musedesk-runtime/src/theater.rs` 12,067 → 12,502 B `19edf6700eae86ca…`、`rust/crates/musedesk-runtime/tests/p2_parity.rs` 27,555 → 28,137 B `3e8e83e6adbd325b…`；两侧 `SIDE_CHAT_SWITCHER_TAB_SCRIPT` / `clickSideTab()` 候选循环 `t !== … continue` + `el.closest('[data-testid="hatch-thread-row"]')` / `el.closest('h1, h2, h3, h4, h5, h6')` 跳过线程行与标题；`p2_parity` 追加两条 `contains` 断言。
- 测试 / CF：`rev67w7_rust_script_test.out` 1,241 B `cd4a07865585e19f…` 16 passed；`rev67w7_electron_tab_test.out` 1,064 B `a29b4af02b110590…` 15 passed；`rev67w7_entry_test.out` 1,227 B `98502c336c87dd0d…` 16 passed（= w4/w6）；`rev67w7_cargo_test.out` 3,053 B `24821a5989d0e9ae…` 224 passed / 0 failed；`rev67w7_cf.py` 4,445 B `4a74381c56a8c7a9…` → `rev67w7_cf.out` 1,725 B `ead31d70a1d65086…` baseline 四条 rc=0、CF1–CF5 全 `named_fail=True restored_identical=True`、`RESULT ALL OK`。
- 构建 / dist：`rev67w7_build.log` 441 B `a1c733157bf4d349…`（2m 38s）→ exe 8,579,584 B `4230ce74f8bfe2c6…` = `dist/MuseDesk/MuseDesk.exe` = zip 内同 sha；README.txt 4,931 B `88959a3736cf9b7f…`（「8,579,584 字节」）；zip 53,890,290 B `3693351306768aeb…`；`rev67w7_dist.out` 610 B `4c1fde1c38de9f61…`；`rev67w7_prep_electron.out` 463 B `3b68b7d998f0116a…`（theater.bundle.js 46,355 B `3b886e875d8de1d8…`）。
- 真站重跑（Electron 40.9.3，admin@huan1 / dwen(haha)，992×752 + 1320×840，A–F 步 + mock F）：`rev67w7_run.out` 10,787 B `2470eb910225fb4a…`（63 行）/`rev67w7_run.console.txt` 10,890 B `43289adcee6ce7a9…`：`electron rc=0 elapsed=72.5s`、**RESULT ALL PASS** 32 条 PASS / 0 FAIL（每账号 16 条；F 824/789、A 2,761/1,189、B 423/26、C 28/48 对 dtA、D 139/145、E 37/31）；修前失败 run 归档 `rev67w7_run_before.out` 10,549 B `b5956b0fbf2c2a14…`（25 PASS / 7 FAIL，`RESULT 7 FAILED`：admin A 4,437 / B 2,022 ms false、dwen F 2,448 ms `__log=[]`、C 307>300 ms）；`rev67w7_probe_before.console.txt` 9,409 B `df30807426271c42…` 记录真实 DOM（`DIV[role=button][tid=hatch-thread-row]`「主聊天」@[85,60,215,36]；`H3 → BUTTON`「旁聊」@[85,96,187,36]；compose@[272,102,24,24]；`roleTabCount=0`）；`rev67w6_probe4.console.txt` 9,110 B `a7d1c3ba914aace8…` HIT `cx:284,cy:114,contains:true` + CLICKNEW `r:true dt:142 url:/thread/new`。
- 收尾：`rev67w7_post.out` 261 B `66a2d1387c264d16…`：真实 `%APPDATA%/muse-desk` 前后快照 `{"files":13278,"bytes":627997122,"newest_mtime":1797911435}` identical True；`rev67w7_ud_before.json` 64 B `802c362469976178…`。
- 第 1 轮结论：**VERDICT: FAIL**（`rev67w7_review.md` 19,598 B `11bdd760f5eeb0b2…`）：阻塞 1 —— `VERIFICATION.md:3108` 引用的 `shots-rev67/electron_newside_admin_huan1_a_trigger_path.png` 写 214,134 B，但盘上已被 14:43 修后重跑覆盖成 28,738 B `66660c7cf6ea6a86…`（`/thread/new` 空页），214,134 B 仅见 `rev67w7_run_before.out` 的 `shot … 214134 B` 行；6 条 LOW（CF `named_fail` 判据查任意行会命中 PASS 行、`:3106`「原 `rev67w6_run.out`」易误读、源码注释未点明真站死路径、计数修正无 `.out`、Electron 守卫仅 `.mjs` 静态断言、Rust 真壳 mock 本轮未重跑）。
- 修复：改 `:3108` 标「当时 214,134 B」+ 写明被覆盖成 28,738 B `66660c7cf6ea6a86…` 的 `/thread/new` 空页 + 指向 `rev67w7_run_before.out` 该行与裁剪图 `_tmp_a_crop.png` 88,274 B；`:3106` 改为「重跑前由 `rev67w6_run.py` 写出、随后被修后重跑覆盖的 `rev67w6_run.out` 归档件」；新增 `rev67w7_fix1.py` 2,547 B `d6335ed3373ff0bc…` → `rev67w7_fix1.out` 256 B `6d35f483812322dd…`（幂等，0 次替换，记录 643,058 B `b5aa4fcc23df887d…`、CRLF 3,145、`32 条 PASS 1 | 33 条 PASS 0 | 16 + 15 1 | 12 + 11 0`）。
- 第 2 轮结论：**VERDICT: PASS**（`rev67w7_review_round2.md` 12,154 B `bbaa408ced6dadd3…`）：阻塞 0；复核 `VERIFICATION.md` 643,058 B `b5aa4fcc23df887d…` 纯 CRLF 3,145、4 个 `M` 无未跟踪、`git diff --check` rc=0、四条测试重跑一致；全文 `214,134` / `214134` / `28,738` / `electron_newside_admin_huan1_a_trigger_path` 各 1 处且语义正确；剩余 LOW 5 条非阻塞（CF 判据、源码注释、Electron 守卫只靠 `.mjs`、Rust 真壳 mock 未重跑、fix1 只记修后状态）。

## rev67w8（2026-12-22，VERIFICATION.md 643,058 → 646,327 B）：分发包洁净重建（干净路径 release 构建，去掉构建机路径）
- 需求：dist zip 要「干净的生成环境，给别人用」；检查 w7 `dist/MuseDesk/MuseDesk.exe`（8,579,584 B `4230ce74…`）带 `\Users\sfkj` 183 次（cargo registry panic 位置）与 `E://第二电脑//Muse desk\muse-desk\rust\apps\desktop` 1 次（tauri `generate_context!` manifest dir）。
- 第一次原地 remap（弃用）：`rev67w8_build.py` 2,313 B `4c8302186580c7ad…` → `rev67w8_build.out` 236 B `4ba2dd1245fe6627…`（5m 02s → 8,578,048 B `f5c9a42bcb2dd1d6…`）：registry 已变 `/build\.cargo\…` 但 tauri 串仍 `E://第二电脑…` 1 次；产物留在仓库 `rust/target/release` 可复核。
- 干净重建：`rev67w8_clean_build.py` 4,069 B `b8431e840c445858…` → `rev67w8_clean_build.out` 300 B `99fd1b51e6a3bf43…`：`git archive HEAD`（`dcf08e9`，151 成员 = 126 文件 + 25 目录，`rev67w8_src.out` 4,289 B `dead6f5e93c9c80b…`）→ `C:/build/muse-desk`，四条 `--remap-path-prefix`（`C://Users//sfkj` / `C:/Users/sfkj` → `/build/home`，`C://build//muse-desk` / `C:/build/muse-desk` → `/build/muse-desk`），`cargo build --release --offline`（`rev67w8_build.log` 8,541 B `fd9168f28bdd8395…`，4m 10s，profile `strip = true`）→ **8,580,096 B `b9e4a3494b13223d9a1edae552a899bb6899bc91a9b43d2e727904195b61aa37`**。
- 扫描 / 对照：`rev67w8_scan.out` 1,083 B `874f198cb8ad3eac…` —— `sfkj` / `第二电脑` / `Muse desk` / `C://Users` / `C:/Users` / `verify-shell` / `rev67` / `P8.47` 全 0；残留 `/build/home` 183（`/build/home\.cargo\registry\src\mirrors.tuna…`，公开镜像名）+ `C://build//muse-desk` 1（中性构建根）；`rev67w8_verify.py` 2,762 B `2a83063fb554dfed…` → `rev67w8_verify.out` 1,318 B `59ea36f6ba055f18…`：zip 5 件 sha 与散件一致、阳性对照 3 个旧 build stdout 各 `第二电脑` 4 + `Muse desk` 4 = 24 命中、末行 OK。
- dist 重组：`rev67w8_dist.py` 3,591 B `054d7a15b90f3cf4…` → `rev67w8_dist.out` 951 B `0a1253cf278b756d…`：`dist/MuseDesk/MuseDesk.exe` 8,580,096 B `b9e4a349…`；`README.txt` 5,077 B `329f6ef1207e7f7c13f963df403389a2f89ee1d53e0a64e465af0a46180056e1`（BOM，「8,580,096 字节」+ 干净路径构建 / 已 strip / 不含用户名与工作区路径）；`MuseDesk-0.1.0-win-x64.zip` **53,891,423 B `ac8c069ea5238d8db7f717c88f992c339f69996683557786f70035e912a0370d`**（5 件套 date_time 2026-12-22 15:35:00，testzip 通过，sha 与散件一致）；`dist/` 顶层仅 `MuseDesk/` 与 zip，`MuseDesk/` 仅 5 件。
- 第 1 轮结论：**VERDICT: PASS**（`rev67w8_review.md` 14,635 B `e642604f0cbc2070…`，阻塞 0 / LOW 10：新 exe 未起壳、旧 exe 不可复核、镜像名仍在、脚本未列 sha 四条已披露边界 + 字面量斜杠 / 重复标签 / remap 只列 2 条 / build.log 被 clean 覆盖 / rustc 未落 log / 「无 target」缺时态六条措辞）。
- 修复：`VERIFICATION.md:3117`–`:3119` 改反斜杠字面量（`E://第二电脑//Muse desk\muse-desk\rust\apps\desktop`、`C://build//muse-desk//rust//apps//desktop`）、扫描清单 `C://Users` / `C:/Users` 各一次、remap 列全四条并带 `--remap-path-prefix=`、原地构建改引 `rev67w8_build.out` 并注明 `rev67w8_build.log` 后被 clean 构建覆盖、rustc 1.100.1 注明来自 `rustc --version` 实测、`C:/build/muse-desk` 加「导出时」并注明构建后新增 `rust/target` 与 `gen/schemas`。
- 第 2 轮结论：**VERDICT: PASS**（`rev67w8_review_round2.md` 10,713 B `e8cdb09682e1d6c9…`）：LOW5–10 七处全部闭合，`VERIFICATION.md` 646,327 B `e546b4fbe647539a…` 纯 CRLF 3,152、`git diff` 仅 +7 行、`git diff --check` rc=0；三份 exe 逐字节同 sha、扫描 0 命中、`rev67w8_verify.py` 复跑 rc=0 与 `.out` 逐字节相同；剩余 LOW 5 条非阻塞（体例 / 口径精度）。

## rev67w10（2026-12-23，VERIFICATION.md 646,327 → 655,228 B）：桌面壳新窗口路由（Tauri 账户 webview 注册 `on_new_window`，Electron parity popup 路由）
- 改动：`rust/apps/desktop/src/main.rs` HEAD 26,932 B → 38,083 B `760cc8e6a234e2f7…`（`git diff --numstat` +238/-1）；`classify_new_window` / `auth_like_popup` / `popup_size` / `PopupRoute` / `new_window_response` / `open_external_url`（ShellExecuteW）/ `ensure_account_window` 的 `.on_new_window(...)` + `#[cfg(test)] mod tests` 3 条（39 passed）。
- 证据：`rev67w10_cargo_test.out` 18,163 B `22748248e0d0c794…` 227 passed / 0 failed（musedesk-desktop 39）；`rev67w10_cf.py` 6,386 B `8bb046d5ec796a45…` → `rev67w10_cf.out` 2,584 B `f442034fea076bf2…`（8 条 CF 全 OK）；`rev67w10_cf_vacuous.out` 223 B `8ef7a3d8f702fe06…`（旧版自指守卫空转复现）；`rev67w10_probe_old.out` 500 B `91645e4c4a52ffe2…` SWALLOWED / `rev67w10_probe_new.out` 758 B `0cd590920766ba21…` POPUP_OPENED；`rev67w10_click_meta_old.out` 2,221 B `3e4b119679042881…`（window.open 被调用但 16 s 无新 page） / `rev67w10_click_meta_new2.out` 1,816 B `86ba9beb9386f497…`（`https://accountscenter.meta.com/` 新 page target，标题 Account settings | Meta）；exe `rust/target/release/musedesk-desktop.exe` 8,613,888 B `42391010f1aa7f41…`。
- 第 1 轮结论：**VERDICT: FAIL**（`rev67w10_review.md` 13,475 B `e1c6a206387a144e…`）：阻塞 1 —— `open_external_url` 用 `cmd /C start "" <url>`，`Command` 不给无空格参数加引号，`mailto:a@b.co?subject=x&body=y` 会被 cmd 在 `&` 处拆开（`window.open("mailto:x?a&calc.exe")` 即任意命令）；阻塞 2 —— `VERIFICATION.md` 的 `rev67w10_click_meta_new2.out` 大小/sha（写 2,317 B `f3d921ae…`，盘上 2,150 B `26f74f6b…`）与 main.rs 旧尺寸/增删行数（写 35,801 B / +189/-1，实为 HEAD 26,932 B / +196/-1）不符；LOW：wry 行号 893→897、`data_directory` 注释机制说错、UA parity、静态断言性质、边界段缺项。
- 修复：`rev67w10_fix1.py` 6,257 B `64f6d65e8d64c819…`：`open_external_url` 改 `#[cfg(windows)]` 直调 `ShellExecuteW`（`#[link(name = "shell32")] extern "system"`，`encode_utf16` 加 NUL，`SW_SHOWNORMAL`），`#[cfg(not(windows))]` 回退 `open`/`xdg-open`；静态断言加 `ShellExecuteW` 在、`Command::new("cmd")` 不在；wry 行号 897；`data_directory` 注释改准；`rev67w10_docs2.py` 9,575 B `ac69d61439316392…` 重写 VERIFICATION.md rev67w10 段（按实测数字）；CF 扩到 8 条（+CF7 ShellExecuteW、+CF8 cmd 回退）；重跑 cargo test / release 构建（8,613,888 B `42391010…`）/ 两条真机探针。
- 第 2 轮结论：**VERDICT: PASS**（`rev67w10_review_round2.md` 13,296 B `b85ab487a5766071…`）：阻塞 0；17 项数字/sha/行数逐项对齐；release exe 导入表含 `ShellExecuteW` 1 次、无 `ShellExecuteA`，全仓无第二条把站点 URL 交给 shell/cmd 的路径；39 passed；8 条 CF `rc=101 restored_identical=True named_fail=True` 行号自洽；剩余 LOW 非阻塞（`src.contains("ShellExecuteW")` 可被注释满足、`!contains("Command::new(\"cmd\")")` 只匹配这一种写法、`cf_vacuous.out` 是修复前 36,217 B 文件的产物、非 Windows 回退未编译验证、`ShellExecuteW` 返回值丢弃、新 exe 的 click 轮询实际只跑 1 次）。

## rev67w10 → dist（2026-12-23，VERIFICATION.md 655,228 → 657,304 B）：分发包按 HEAD 250fed5 干净重建
- 构建：`rev67w10_clean_build.py` 3,804 B `80bd16cb…` 用 `git archive HEAD`（`250fed5`，151 条目，`rev67w10_src.out`）导出到 `C:/build/muse-desk`，四条 `--remap-path-prefix`，`cargo build --release --offline`（`rev67w10_build.log` 8,541 B `11e6f84f…`，3m 06s）→ exe **8,614,400 B `59a860723a772de9…`**。
- 扫描 / dist / 校验：`rev67w10_scan.out` 1,083 B `215b4f30…`（10 个 token 全 0；`/build/home` 183、`C:\build\muse-desk` 1）；`rev67w10_dist.py` 4,000 B `e9051097…` → `rev67w10_dist.out` 946 B `b9aa74a0…`：`dist/MuseDesk/MuseDesk.exe` 8,614,400 B `59a86072…`、`README.txt` 5,077 B `774d890cebe42dab…`（8,614,400 字节、日期 2026-12-23）、zip **53,905,597 B `d8a6e841b67af5de…`**；`rev67w10_verify.py` 2,796 B `f48a921c…` → `rev67w10_verify.out` 1,318 B `74973583…`（zip 5 件 sha 一致、干净扫描 0、阳性对照 24 命中、`OK`）；dist exe 真机 UI 点击 → `rev67w10_click_meta_dist.out` 1,790 B `93acca00ae2a9034…`（`window.open calls ["https://accountscenter.meta.com/"]`、`t+0.0s targets 2` 含 accountscenter page）。
- 第 3 轮结论：**VERDICT: PASS**（`rev67w10_review_round3.md` 10,649 B `2f4adf7c091743b2…`）：阻塞 0；12 个 verify-shell 文件字节/sha、构建日志 remap 与 3m 06s、dist/zip/README/本地 exe 哈希、干净扫描自扫全 0、`click_meta_dist.out` 内文、`git diff --check` rc=0、`C:/build/muse-desk` 126 个受控文件与 `git ls-tree -r HEAD` 全等均核实；剩余 LOW 5 条非阻塞（`/build/home 183` 出自 `rev67w10_verify.out` 而非 `scan.out`、exe 偏移 6,440,656 处残留 1 条 `C:\build\muse-desk\rust\apps\desktop`（工作区 remap 对 tauri-build 字面值无效，不含用户名）、阳性对照只覆盖 2 类 token、前瞻表述不可验证、未重跑 UI 探针只核产物）。

## rev67w11（2026-12-23，VERIFICATION.md 654,134 → 671,398 B）：删除项目 + 群聊简化（`allBots` / 角色自动主持·审核 / 左侧点 Bot 改角色）

- 需求（用户原话）：「增加一个删除的功能，另外，群组我希望的是简单一点的，我把所有的muse都拉进来，我单独给他们配置好角色，让他们能相互配合工作，这能实现吗」→ 能。
- 改动（11 个代码/测试文件 `git diff --numstat` 合计 **+871/-81**，`VERIFICATION.md` +16/-0，`git diff --check` rc=0）：项目删除三层（`projects.rs` `safe_project_id` + `delete_project` 28 行；`bot_cmds.rs` `#[tauri::command] delete_project` → `delete_project_checked` 运行中拒绝 57/-2；`main.rs` 注册 1 行；`app.js` 项目行 ✕ `deleteProjectFlow`：`wb.busy` 返回 → `confirm` → `invoke("delete_project")` → 删的是当前项目就清空 `wb.*` + `localStorage` layout 键 → `refreshWorkbench`）；群聊简化（`catalog.rs` 默认 config 首位 `"allBots": false` 3 行；`executor.rs` `run_group_chat` 61/-25：`allBots` 为真取全部 `enabled` Bot、全停用 → config 错 `allBots is on but there is no enabled bot`，`leadBotId`/`deciderBotId`/`reviewerBotId`/`reworkFrom` 留空按成员 `Bot.role`（Lead / Judge / Reviewer）回退，显式值仍优先并校验；`app.js` 215/-26：`wb.editingBotId` + `openBotForm` 复用表单走 `update_bot`、`addNode("group_chat")` 默认 `allBots:true` + `reviewerBotId:""` + `reworkFrom:""`、`#ins-group-all` change（勾上 → 全部启用 Bot；取消 → `botIds` = 当前勾选框集合）、`renderGroupMembers` + `renderGroupRoleList` 角色摘要、`memberBotIdsOf`；`index.html` 31/-25：`#ins-group-all`(197) → `#ins-group-bots`(198) → `#ins-group-roles`(199) → `<details class="ins-adv">`(200)「高级设置（一般不用动）」+ 教程 step0/step5；`style.css` 59 行；测试 `p3_flow.rs` +40 `delete_project_removes_the_directory_and_refuses_bad_ids`、`p8_group_chat.rs` +159 `group_chat_all_bots_puts_every_enabled_bot_in_the_room` / `group_chat_role_defaults_pick_the_lead_and_the_reviewer`、`ui_smoke.mjs` +217/-3）。
- 证据：`rev67w11_cargo.out` 18,447 B `fa091a14a9f76d63…` → `cargo test --workspace --offline` **231 passed / 0 failed**（14 行 test result：0/35/40/7/24/14/4/26/13/34/21/13/0/0）；`rev67w11_smoke.out` 23,652 B `514dda45a2c06938…` → `node scripts/ui_smoke.mjs` **460 passed, 0 failed, 460 total**；`rev67w11_cf.py` 9,599 B `0abcae16134d3b68…` → `rev67w11_cf.out` 4,600 B `36e09d2be5425afe…`：14 条单点突变全 `rc≠0 restored_identical=True test_run_failed=True named_fail=True -> OK`，39 行、末行 `RESULT ALL OK`；文件 sha16：`app.js` 118,883 `b4efb80c3f5a54b7…`、`index.html` 40,150 `abca2eebbcb347b2…`、`style.css` 42,829 `53ec6c155e8e0dbe…`、`ui_smoke.mjs` 175,129 `c4f1843087646fb8…`、`projects.rs` 10,158 `6abc262ae570ce8c…`、`bot_cmds.rs` 109,056 `b4e11fd58ed6b976…`、`main.rs` 38,122 `a5a19591597d29f7…`、`catalog.rs` 5,454 `30d395abcdd14bbf…`、`executor.rs` 145,642 `bfa72c6df3f821bd…`、`p3_flow.rs` 30,653 `693a0bc21dba4106…`、`p8_group_chat.rs` 67,093 `61cfb227e3939e28…`。
- 第 1 轮结论：**VERDICT: PASS**（`rev67w11_review.md` 18,783 B `801fb11b35c13dc8…`）：阻塞 0，13 条 LOW。修复：LOW-2 `addNode("group_chat")` 的 `reworkFrom` 改留空（P8.35 两条断言同步 `""`）、LOW-4 `renderGroupMembers` 在 `allBots` 开时按全部启用 Bot 画勾选框、LOW-1 教程 step5 `no_reviewer` 句子改准；CF 10 → 13 条（CF11–CF13），smoke 458 → 459。
- 第 2 轮结论：**VERDICT: FAIL**（`rev67w11_review_round2.md` 15,645 B `5ec1d9e54b77aae0…`）：阻塞 1（B-1：`VERIFICATION.md:3167` 段末句声称「LOW-12 的见下由本轮文末的 dist 段补上」「其余 LOW 记录在 REVIEW.md」，但盘上无 dist 段、`REVIEW.md` 里 rev67w11 = 0、dist exe 仍是 rev67w10 构建）+ 12 条 LOW（沿用 9 + LOW-14 取消勾选 allBots 不刷新 `botIds` / LOW-15 allBots 开时勾停用 Bot 的 UI 假象 / LOW-16 三处措辞）。修复：`rev67w11_docs3.py` 6,865 B `9e2f1e26564c3cef…` 重写 rev67w11 段——删掉悬空句并明说「本轮未重建 dist（exe 8,614,400 B）」、LOW 指针改到 `verify-shell/rev67w11_review*.md`、补第 2 轮记录、LOW-16 三处措辞（DOM 顺序 `#ins-group-all`(197) → `#ins-group-bots`(198) → `#ins-group-roles`(199)；bot-3 清理是 `filter` 非 `pop`；新节点 `reworkFrom === ""` 归 P8.35:1041）；LOW-14 修复：`app.js` `#ins-group-all` 取消分支加 `else cfg.botIds = [...document.querySelectorAll("#ins-group-bots input:checked")].map((c) => c.value);`、`ui_smoke.mjs` 加断言（`rev67w11: unticking 全部 Bot 都进群 keeps the Bot created later (bot-3) as a member`）→ 460 passed、CF 加 CF14 → 14 条。
- 第 3 轮结论：**VERDICT: FAIL**（`rev67w11_review_round3.md` 20,111 B `24681afa64f71012…`）：阻塞 2（B-1 `VERIFICATION.md:3159` 写 `+868/-81` 实为 `+871/-81`、`:3163` `app.js` 写 `+212/-26` 实为 `+215/-26`（LOW-14 修复加的 3 行没回填）；B-2 `:3163` 把 `#ins-group-all` 取消分支写成「保留当前 `botIds`」，与盘上代码相反、与同段 LOW-14 自述矛盾）+ LOW-17（`:3186`「`rev67w11_cf.out` 40 行」实为 39 行）+ LOW-18（`:3165`「14 个 test result 行」只列了 13 个，漏 `musedesk-core lib 0`）。修复：`rev67w11_docs4.py` 2,402 B `8982197aa4b70f42…` 5 处替换（`+871/-81`、`+215/-26`、取消分支改「`botIds` = 当前勾选框集合（含节点建好后新建的启用 Bot）」、`39 行`、列表补 `musedesk-core lib 0、`）。
- 第 4 轮结论：**VERDICT: PASS**（`rev67w11_review_round4.md` 14,417 B `111df7644995d9df…`，首行 `VERDICT: PASS` + 第 2 行 `<!-- reviewed-by: independent-subagent -->`）：阻塞 0，LOW 5（文档层面：段内未记第 3 轮、取消分支括注双右括号、LOW 编号混轮次、CF8/CF14 次级失败行重叠、rev67w10 构建由字节+mtime 间接佐证）。本人实跑复核：`git status --short` 12 个 `M`、`git diff --numstat` 11 文件 +871/-81（`app.js` 215/26）、`git diff --check` rc=0；`cargo test --workspace --offline` 231 passed / 0 failed；`node scripts/ui_smoke.mjs` 460 passed；11 个文件 + 6 个证据文件字节/sha16 全对；CF 14 条 old 串 `count == 1`、`cf.out` 14 条 OK；四类旧值残留 0 次。
- 边界：删除不可恢复（无回收站），运行中的项目先「取消」再删；`delete_project` 只删 `<root>/projects/<id>/`；`allBots` 是运行时动态成员（新建的启用 Bot 自动入群、停用的不入群）；显式 `botIds` 只在 `allBots:false` 生效；角色回退只看 `Bot.role`；缺 reviewer 时 `verdict = "no_reviewer"` 语义不变。
- 未改的 LOW（记录在 `verify-shell/rev67w11_review.md` / `rev67w11_review_round2.md` / `rev67w11_review_round4.md`）：3（`syncGroupBots` 勾满回置 `allBots=true`）、5（`deleteProjectFlow` `wb.busy` 静默 return）、6（无 `project.json` 孤儿目录 `Ok(false)`）、7（Windows 保留设备名）、8（`is_running` → `remove_dir_all` TOCTOU）、9（allBots 时停用 Bot 不进 `skipped`）、10（`byId()` 不看成员）、11（卡片 meta reviewer 取序）、13（smoke 未覆盖三分支）、15（allBots 开时勾停用 Bot 的 UI 假象）。
- 交付收尾：第 4 轮审议时 rev67w11 的 dist 尚未重建（`dist/MuseDesk/MuseDesk.exe` 仍是 rev67w10 的 8,614,400 B）；随后已按 `rev67w11_clean_build3.py` → `rev67w11_dist.py` → `rev67w11_verify.py` 重建（见下节 `rev67w11 → dist`）。

## rev67w11 → dist（2026-12-23，VERIFICATION.md 671,398 → 675,680 B）：分发包按 HEAD 2a371a4 干净重建

- 构建：`rev67w11_clean_build2.py` 4,002 B `11195dbd25306464…` 用 `git archive HEAD`（`2a371a4`，151 条目，`rev67w11_src.out` 4,301 B `89ad41f5cfb87cb6…`）导出到全新目录 `C:/build/muse-desk-w11`（旧的 `C:/build/muse-desk` 不动：沙箱 bulk-delete 守卫拒绝 rmtree 3,747 个文件，首跑 EXIT=1 `[safe-delete][SAFE_DELETE_BULK_CONFIRM_REQUIRED]`），四条 `--remap-path-prefix`（`C:\Users\sfkj` / `C:/Users/sfkj` → `/build/home`；`C:\build\muse-desk-w11` / `C:/build/muse-desk-w11` → `/build/muse-desk`）；首跑 `cargo build --release --offline` 卡在 `rustc --crate-name jsonptr`（约 24 分钟 2.30 s CPU），结束进程后用 `rev67w11_clean_build3.py` 3,962 B `3f1d967ab90309fd…`（同目录复用 target 缓存）重跑 → `rev67w11_build.log` 1,024 B `aa5d23c3f96d0c7f…` rc=0 elapsed 104.5s（`Finished` + 反引号 release + `in 1m 44s`）→ exe **8,615,424 B `2cead4d7588d4242…`**；`rev67w11_clean_build.out` 361 B `784a46848a4d30c7…`（build3 成功输出）。
- 扫描 / dist / 校验：`rev67w11_scan.out` 1,078 B `7dd24e0be21f40f1…`（10 token 全 0；`/build/home` 183、`C:\build\muse-desk-w11\rust\apps\desktop` 1，tauri-build 字面量、不含用户名）；`rev67w11_dist.py` 4,886 B `0b2ad2484e41e14a…` → `rev67w11_dist.out` 946 B `1e2ee79f682b65b0…`：`dist/MuseDesk/MuseDesk.exe` **8,615,424 B `2cead4d7588d4242…`**（先 `Stop-Process` 掉 15:07 占用旧 exe 的实例才覆盖成功）、`README.txt` 5,659 B `0074e7515d0ae8b3…`（BOM，「8,615,424 字节」+ rev67w11 说明行）、`MuseDesk-0.1.0-win-x64.zip` **53,910,160 B `0b27634c7a5bc7c1…`**（5 件套 date_time 2026-12-23 16:00:00，testzip 通过，sha 与散件一致）；`rev67w11_verify.py` 2,796 B `eaee7d6656d02860…` → `rev67w11_verify.out` 1,318 B `7765a26677027636…`（zip 5 件一致、exe 干净扫描 0、阳性对照 24 命中、末行 `OK`）。
- 第 5 轮结论：**VERDICT: PASS**（`rev67w11_review_round5.md` 14,849 B `a74b33cdf0b57236…`，首行 `VERDICT: PASS` + 第 2 行 `<!-- reviewed-by: independent-subagent -->`）：阻塞 0，LOW 6（LOW-1 本节点闭合；LOW-2 `rev67w11_clean_build.out` 归属表述易读成首跑证据；LOW-3 README 写「在干净路径 `C:\build\muse-desk` 构建」而实际根是 `C:\build\muse-desk-w11`（remap 目标 /build/muse-desk，exe 内 1 条 tauri-build 字面量）；LOW-4「启动 6 s 后 pid 63748 仍在」无落盘日志；LOW-5 `rev67w11_dist.py` docstring 仍写 `rev67w11_clean_build.py`；LOW-6 `REVIEW.md` 节头字节区间不首尾相接，rev67w10 遗留）。复核证据：HEAD = `origin/main` = `2a371a4`、`git diff --check` rc=0、`git diff 314d636..HEAD --stat` 13 个文件无夹带；dist exe 与 `C:/build/muse-desk-w11/rust/target/release/musedesk-desktop.exe` 同 sha；`rev67w11_verify.py` 复跑输出与 `rev67w11_verify.out` 逐字节相同；`C:/build/muse-desk-w11` 源码树 = `git ls-tree 2a371a4` 的 126 个受控文件 + 4 个 tauri-build 生成物。

## rev67w12（2026-12-24，VERIFICATION.md 675,680 → 685,690 B）：账号页改主窗口子 webview（「一体」）+ WebView2 权限条进程内应答

- 需求（用户原话）：「这很明显就是页面的一个bug」→「你这不仅仅是页面的问题，是本身程序也有问题吧」→「你代码有问题，你就去修复代码，我觉得就是你嵌入的edge的页面是有问题的，为什么不能做成一体？」
- 根因：白条 = WebView2 原生权限提示气泡（不在 DOM、CSS 改不掉、标题栏盖不住）；账号页 = 独立无边框 `WebviewWindow` + 屏幕坐标叠在 stage 上。
- 改动：8 文件 +376/-146（`main.rs` 403 行、`theater_cmds.rs` 34、`bot_cmds.rs` 20、`video_site.rs` 6、`Cargo.toml` 4、`view_spec.rs` 12、`rust/README.md` 37、`DESIGN-bot-project.md` 6；`git diff --check` rc=0）：`permission_response`（Allow: Microphone/Camera/Notifications/ClipboardRead/Autoplay/AutomaticDownloads，其余 Deny，永不 `Default`）+ 三处 `on_permission_request`（app 级 / 账号子 webview / popup）；`Cargo.toml` 给 `tauri` 加 `unstable`；`ensure_account_view` = `main.add_child(WebviewBuilder…, 零尺寸)` + `hide()` + `set_zoom`；`apply_view_rect` 取代 `screen_rect` / `apply_rect`；全部命令改 `get_webview` / `webviews()`；`&WebviewWindow` → `&Webview`；单实例 `CreateMutexW` + `fatal()`；审议后三修（BLOCKER-1 `setup` 里 `main.set_decorations(false)`、HIGH-1 `.focused(false)`、HIGH-2 零尺寸创建）；文档同步。
- 证据：`rev67w12_cargo3.out` 18,682 B `8a2c9be2688c7d75…` → **233 passed / 0 failed**（14 suite：0/35/42/7/24/14/4/26/13/34/21/13/0/0）；`rev67w12_smoke2.out` 23,657 B `ff8e9887bfc63ffd…` → **460 passed**；`rev67w12_cf.py` 4,788 B `483c35be6251f32d…` → `rev67w12_cf.out` 3,666 B `084a82c4aa50174c…`（CF1–CF7 全 OK，`restored_identical=True`，`main.rs` 48,889 B `36741f2b63096092…`）；真机 `rev67w12_live2.out` 1,726 B `d69a2b8f35c9df92…`（`TAURI_DRAG_RESIZE_BORDERS` 存在；1100x700 → (8,1,1084,691) / (284,57,796,623)）、`rev67w12_perm2.out` 850 B `e7cd53e0469bf90c…`（`PERM ?x=5 {"notif":"granted","geo":"DENIED(1)"}`，截图 `rev67w12_perm6.png` 33,075 B，`accounts.json` 逐字节还原）、`rev67w12_single.out` 184 B `aa5089b461a7230a…`（第二实例 rc=0 0.04 s，1 进程）；`rev67w12_diff.patch` 51,442 B `9e839fea0c1d08ac…`。
- 第 1 轮结论：**VERDICT: FAIL**（`rev67w12_review.md` 14,953 B `c2e91da0dd55284c…`）：BLOCKER-1（`unstable` → 主窗自己的 webview 变 `WindowChild`，无边框主窗丢边缘拖拽缩放）+ HIGH-1（子 webview 创建即抢焦点）+ HIGH-2（整幅创建先画一帧 / doc 注释与代码不符）+ LOW 9。修复：`main.set_decorations(false)`、`.focused(false)`、零尺寸 + `hide()`、`AutomaticDownloads`、async 注释、`view_spec.rs` doc、`rust/README.md` / `DESIGN-bot-project.md` 同步；测试加 4 条断言（`main.set_decorations(false)` / `.focused(false)\r\n` / `LogicalPosition::new(0.0, 0.0)` / `LogicalSize::new(0.0, 0.0)`），CF 4 → 7 条。
- 第 2 轮结论：**VERDICT: PASS**（`rev67w12_review_round2.md` 17,689 B `578a0ba7aa425c49…`，首行 `VERDICT: PASS` + 第 2 行 `<!-- reviewed-by: independent-subagent -->`）：必须修项 0；残留 LOW（`.focused(false)\r\n` 断言依赖 CRLF、doc 里 `rx.recv` 行号不精确、Linux 同源回归未补、`AutomaticDownloads` 未在 Electron 侧核对、交互式鼠标拖拽 / 焦点 / 闪帧无真机测量）。
- 边界：`unstable` 为内部使用；popup 仍是独立 `WebviewWindow`（Electron parity）；`permission_response` 新增权限种类默认拒绝（`#[non_exhaustive]`）；观察（未定位）：已加载 muse.ai 的账号子 webview 原地 `navigate` 到本地探针页在一个实例里未生效（服务端确实收到 `GET /perm.html`，连接被客户端中止），同实例 `perm.html?x=3 → ?x=4` 与新起实例直接加载探针页均正常；`navigate` 语义本轮未改（同一条 wry 调用）。

## rev67w12 → dist（2026-12-24，VERIFICATION.md 685,690 → 688,107 B）：分发包按 HEAD 1e657ce 干净重建

- 构建：`rev67w12_clean_build.py` 3,990 B `ba105f2dc107d5a0…` 用 `git archive HEAD`（`1e657ce`，151 条目，`rev67w12_src.out` 4,301 B `aa137b5d9fe7b167…`）导出到全新目录 `C:/build/muse-desk-w12`，四条 `--remap-path-prefix`（`C:\Users\sfkj` / `C:/Users/sfkj` → `/build/home`；`C:\build\muse-desk-w12` / `C:/build/muse-desk-w12` → `/build/muse-desk`）；`rev67w12_build.log` 8,565 B `1347b0fe07a6d18c…` rc=0 elapsed=215.3s → exe **8,637,440 B `20771f414aafb373…`**（`rev67w12_clean_build.out` 366 B `ec0edbde0ad3c70d…`）；`rev67w12_scan.out` 1,048 B `70d28e138e5a7220…`：10 个 token 全 0，`/build/home` 有、`C:\build\muse-desk-w12\rust\apps\desktop` 1 条（tauri-build 字面量）。
- dist / 校验：`rev67w12_dist.py` 4,714 B `dd0fc6849f588133…` → `rev67w12_dist.out` 951 B `c08ad6292e54fa77…`：`dist/MuseDesk/MuseDesk.exe` **8,637,440 B `20771f414aafb373…`**、`README.txt` 6,068 B `1ab4fc3593fda817…`（BOM，标题日期 2026-12-24，「8,637,440 字节」+ rev67w12 说明句）、`MuseDesk-0.1.0-win-x64.zip` **53,916,737 B `4906475b2ea471a1…`**（5 件套 date_time 2026-12-24 16:00:00，sha 与散件一致）；`rev67w12_verify.py` 2,796 B `2f64a846bda33d55…` → `rev67w12_verify.out` 1,323 B `1efe0d18f38cdd48…`（zip 5 件一致、exe 干净扫描 0、阳性对照 24 命中、末行 `OK`）。
- 启动实测：`rev67w12_dist_launch.py` 1,930 B `3cacbd277ff1d9e7…` → `rev67w12_dist_launch.out` 554 B `31b77ccc76658b2b…`：dist exe pid 113160 9 s 后存活，主窗口子窗口含 `TAURI_DRAG_RESIZE_BORDERS` (8,1,1280,820)、主 webview (8,1,1280,820)、账号子 webview (284,57,992,752)（`Muse` 已加载）。

## rev67w13（2026-12-24，VERIFICATION.md 688,107 → 695,733 B）：标题栏「最小化 / 最大化 / 关闭」复活

- 现象（boss 截图 15:28）：账号页显示出来后标题栏「─ / ▢ / ✕」点了没反应。
- 根因：rev67w12 把账号页变成主窗口的子 webview（`acct-<id>`）后，`tauri::Window::is_webview_window()`（`all(webviews on this window have label == window label)`）让 `app.get_webview_window("main")` 返回 `None`；三个命令 `if let Some(main) = ... { } Ok(())` 静默跳过（invoke 仍 resolve `ok`）。同一个坑让 `new_window_response` 的 owner 查询拿不到 `main` → 弹窗无 owner。
- 修复：新增 `main_window()` = `app.get_window("main").ok_or_else(...)`；三个命令改用 `main_window(&app)?`；`setup` 改 `app.get_window("main")`；弹窗 owner 改 `get_window(&route.owner)` + Windows `builder.owner_raw(hwnd)`；新增测试 `tests::titlebar_commands_resolve_the_main_window_not_a_webview_window`（8 条不同断言 / 9 条 assert）。
- 第 1 轮独立审议 **FAIL**（`rev67w13_review.md` 19,903 B `fd2f5665b8b15077…`）：HIGH-1 弹窗 owner 错用 `parent_raw`（tao `Parent::ChildOf` = `WS_CHILD`，钉在主窗客户区），改前 `parent(&WebviewWindow)` 在 Windows 上走的是 `owner()`（`Parent::OwnedBy`）→ 改 `owner_raw(hwnd)`；MEDIUM-1 文档改前字节数 48,699 → 实测 48,889（HEAD blob 47,699 + 1,190 行 CR）；LOW-4 非 Windows `owner` 未使用 → cfg 拆分支；LOW-3 `popup.py` 的 `of=` 改 `GetParent(h)` + docstring；`GW_OWNER` 常量 8 → 4（原先 owner 栏恒 None）并重跑改前 / 改后。
- 第 2 轮独立审议 **PASS**（`rev67w13_review_round2.md` 14,616 B `e39545a9884ff2fd…`，首行 `VERDICT: PASS` + 独立签名行）：第 1 轮 HIGH/MEDIUM/LOW 逐条验收已落地或如实登记未修，无新 BLOCKER/HIGH/MEDIUM；LOW-A 文档写 `rev67w13_review.md` 19,639 → 19,903 已改，LOW-C 措辞（`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` 环境变量而非 exe 参数）已改。
- 证据：`rev67w13_diff.patch` 6,126 B `cd858bc40a2e618f…`（= `git diff` 逐字节）；CF 7 条全 OK（`rev67w13_cf.out` 3,876 B `6ef356473db96793…`，7×`restored_identical=True`）；真机 `rev67w13_live_before.out`（991 B `717443cac058186d…`：三次 invoke ok 但 iconic=0 / zoomed=0 / 进程存活）→ `rev67w13_live_after.out`（978 B `40864a68c4ed1865…`：iconic=1 / zoomed=1 / 再 toggle zoomed=0 / 进程退出）；弹窗 `rev67w13_popup_before.out`（463 B `36cb051a5e97a1e9…`：弹窗 owner=None）→ `rev67w13_popup_after.out`（465 B `6d3712afa647afaa…`：弹窗 owner=主窗 hwnd 12782274）；`cargo test --workspace --offline` 14 suite 234 passed / 0 failed（`rev67w13_cargo.out` 18,659 B `4b71657de9e4accd…`）；`ui_smoke.mjs` 460 passed（`rev67w13_smoke.out` 23,652 B `514dda45a2c06938…`）。
- 未修（记录）：`live.py` 无 invoke 前 `acct-*` 子 webview 计数、`UNMAXIMIZE WORKS` 判据在改前空转（文档未引用）；新测试为源码切片 grep 断言（仓库既有风格）。

## rev67w13 → dist（2026-12-24，VERIFICATION.md 695,733 → 698,255 B）：分发包按 HEAD f9cb8f3 干净重建

- 构建：`rev67w13_clean_build.py` 3,990 B `1739fc49f785d28b…` 用 `git archive HEAD`（`f9cb8f3`，151 条目，`rev67w13_src.out` 4,301 B `ff649a371ccdb263…`）导出到全新目录 `C:/build/muse-desk-w13`，四条 `--remap-path-prefix`（`C://Users//sfkj` / `C:/Users/sfkj` → `/build/home`；`C://build//muse-desk-w13` / `C:/build/muse-desk-w13` → `/build/muse-desk`）；`rev67w13_build.log` 8,565 B `c3cfbb163593c6ba…` rc=0 elapsed=168.6s（`Finished` release profile `in 2m 48s`）→ exe **8,635,904 B `0ff7bf68bf993d64…`**（`rev67w13_clean_build.out` 361 B `fbbcd270ed0ea4f8…`）；`rev67w13_scan.out` 1,066 B `a1ed43ce1b86797b…`：10 个 token 全 0，`/build/home` 183、`C://build//muse-desk` 1 条（tauri-build 资产 resolver 字面量，中性构建根名）。
- dist / 校验：`rev67w13_dist.py` 3,739 B `ac721ef6ec0d2727…` → `rev67w13_dist.out` 946 B `c815b36f54149e3e…`：`dist/MuseDesk/MuseDesk.exe` **8,635,904 B `0ff7bf68bf993d64…`**、`README.txt` 6,068 B `4533a4d945a3a17f…`（BOM；只改 `MuseDesk.exe` 行的字节数为 8,635,904，日期与 rev67w12 说明句保留）、`MuseDesk-0.1.0-win-x64.zip` **53,915,942 B `5c8b87e8b4364a90…`**（5 件套 date_time 2026-12-24 16:00:00，testzip 通过，zip 内 5 件 sha 与散件一致）；`rev67w13_verify.py` 2,796 B `8d197aca73b7ba81…` → `rev67w13_verify.out` 1,318 B `94a2bfcbb2efebf3…`（zip 5 件一致、exe 干净扫描 0、阳性对照 3 个旧 build stdout 各 8 命中 = 24、末行 `OK`）。
- 启动实测：`rev67w13_dist_launch.py` 1,930 B `fb61573335d3e859…` → `rev67w13_dist_launch.out` 554 B `322ae20a23586c39…`：dist exe pid 4148 9 s 后存活，主窗口子窗口含 `TAURI_DRAG_RESIZE_BORDERS` (8,1,1280,820)、主 webview (8,1,1280,820)、账号子 webview (284,57,992,752)（`Muse` 已加载），随后 kill。
- 按钮实测（dist exe 本体）：`rev67w13_live.py <dist exe> dist` → `rev67w13_dist_buttons.out` 885 B `19bc7fd039273f8d…`：`MINIMIZE WORKS: True` / `MAXIMIZE WORKS: True` / `UNMAXIMIZE WORKS: True` / `CLOSE WORKS: True (pid 43612 alive=False)` → `RESULT minimize=True maximize=True close=True`。

## rev67w14（2026-12-24，VERIFICATION.md 698,255 → 706,602 B）：✕ → 「关闭 / 后台运行」+ 系统托盘图标

- 需求（boss 原话）：「我点X的时候，可以选择关闭还是后台运行，后台运行需要在我的电脑上有运行图标」+ 任务栏托盘截图。
- 改动（7 文件 +337/-5；`rev67w14_diff.patch` 29,091 B `750d32ef43590eb1…`；`git diff --check` rc=0）：`Cargo.toml` tauri 加 `tray-icon`；`main.rs`（58,200 B `2c3a8430efae1419…`）`window_close` 改 `app.exit(0)` + 新增 `window_hide_to_tray` / `show_main_window` / `build_tray`（`TrayIconBuilder::with_id("musedesk-tray")`、菜单 `tray-show`/`tray-quit`、左键还原、图标取 `default_window_icon()`）+ `CloseRequested` → `prevent_close()` + `show_main_window(&handle)` + `emit_to("main", "close-requested", ())` + `setup` 建托盘（失败只 `eprintln`）+ `generate_handler!` 注册 + 新测试 `tests::close_button_offers_background_run_and_the_tray_brings_the_window_back`（21 条 assert：Rust 14 / html 4 / js 3）；`ui/index.html` `#close-dialog`（取消 / 后台运行 / 退出程序）+ `ui/style.css` + `ui/app.js`（`openCloseDialog`/`closeCloseDialog`、`accounts_set_visible(false)` 隐藏盖在 HTML 上的账号子 webview、Escape、`listen("close-requested")`）；`scripts/ui_smoke.mjs` 假后端 + 9 条断言；`rust/README.md`。
- 独立审议：**VERDICT: PASS**（`rev67w14_review.md` 20,397 B `c263f3cced2462a0…`，首行 `VERDICT: PASS` + 独立签名行）：Tauri 2.13.1 / tray-icon 0.27.0 API 逐条核对、`ExtractIconExW` 实测 exe 有图标资源、`app.exit(0)` 不走 `CloseRequested` 无循环、`cleanup_before_exit` 清托盘、复算全部字节/sha/统计一致；2 MEDIUM + 6 LOW。
- 审议后修正（`rev67w14_patch2.py` 2,064 B `5af9c9673022a59a…`）：MEDIUM-1 `window_hide_to_tray` 加 `if app.tray_by_id("musedesk-tray").is_none() { return Err("tray icon is not available") }`（无托盘不许藏窗）；MEDIUM-2 `CloseRequested` 先 `show_main_window(&handle)` 再 `emit_to`（最小化/隐藏时对话框不至于开给空气看）；LOW-4 文档计数改正（Rust 断言 12→14、总 18→21；smoke 新增 10→9）。未修记录：LOW-1 第二实例 `SW_RESTORE` 后 tao 缓存仍隐藏、LOW-2 主 webview 崩溃时无法系统侧关闭、LOW-3 托盘右键菜单/`tray-show`/`tray-quit` 无自动化无真机点击、LOW-5 `Escape` 监听共存、LOW-6 无焦点陷阱。
- 证据：`cargo test --workspace --offline` 14 suite **235 passed / 0 failed**（desktop 44）（`rev67w14_cargo.out` 18,749 B `70e60267f431ee30…`）；`ui_smoke.mjs` **469 passed / 0 failed**（`rev67w14_smoke.out` 24,264 B `d0221fa8c8767cf5…`）；CF 10 条全 OK（`rev67w14_cf.py` 6,372 B `827afc0251ba2c33…` → `rev67w14_cf.out` 5,605 B `d5818709bce9d6ef…`，10× `restored_identical=True`）；真机 `rev67w14_live.py` 6,312 B `6804c3b43f41b409…` → `rev67w14_live_after.out` 835 B `72987536fe7dfa0e…`：`RESULT dialog=True hide_to_tray=True tray_restore=True alt_f4=True minimized_close=True quit=True`；截图 `rev67w14_dialog.png` 51,208 B `e22974cf7672c8e5…`。
- 中途失败并修正：新测试断言 JS 转义少一个 `(`（`$\"btn-close\")`）→ 改 `$(\"btn-close\")`；smoke 2 条断言假设当前在账号页而上一段 chat 测试停在 `chat` 页（`wb.tab === "chat"` 时还原正确保持隐藏）→ 块首显式切回账号页 + 加前置断言。
- 未做： 「记住我的选择」勾选框；独立托盘图标（用 exe 图标资源）；Windows 11 托盘溢出区默认收纳（用户自行拖出固定）。

## rev67w14 → dist（2026-12-24，VERIFICATION.md 706,602 → 709,242 B）：分发包按 HEAD c2d1e8d 干净重建

- 构建：`rev67w14_clean_build.py` 3,990 B `c4c68af914c15827…` 用 `git archive HEAD`（`c2d1e8d`，151 条目，`rev67w14_src.out` 4,301 B `a98185c462daa2e5…`）导出到全新目录 `C:/build/muse-desk-w14`，四条 `--remap-path-prefix`（`C://Users//sfkj` / `C:/Users/sfkj` → `/build/home`；`C://build//muse-desk-w14` / `C:/build/muse-desk-w14` → `/build/muse-desk`）；`rev67w14_build.log` 8,596 B `56e673db29ea2e72…` rc=0 elapsed=179.1s（`in 2m 58s`）→ exe **8,846,848 B `e9bbbde1bab61e9c…`**（+210,944 B：tray-icon + muda 进包）；`rev67w14_clean_build.out` 361 B `fcc82627a8d074ed…`；`rev67w14_scan.out` 1,057 B `6bfb3877713b6619…`：10 个 token 全 0，`/build/home` 有、`C://build//muse-desk` 1 条（tauri-build 字面量）。
- dist / 校验：`rev67w14_dist.py` 3,739 B `e9444b83338f49b2…` → `rev67w14_dist.out` 946 B `430baee9e745a848…`：`dist/MuseDesk/MuseDesk.exe` **8,846,848 B `e9bbbde1bab61e9c…`**、`README.txt` 6,068 B `c081715024fe4d04…`（BOM；只改 exe 行的字节数）、`MuseDesk-0.1.0-win-x64.zip` **53,989,133 B `f8fafca8ed7050ae…`**（5 件套 date_time 2026-12-24 16:00:00，testzip 通过，sha 与散件一致）；`rev67w14_verify.py` 2,796 B `a1e459f5b874bf9d…` → `rev67w14_verify.out` 1,318 B `ba6ea369b1b2b36c…`（zip 5 件一致、exe 干净扫描 0、阳性对照 24 命中、末行 `OK`）。
- 启动实测：`rev67w14_dist_launch.py` 1,930 B `d5a72220b4bf0279…` → `rev67w14_dist_launch.out` 553 B `3671ca8f74ae31e4…`：dist exe pid 29108 存活，`TAURI_DRAG_RESIZE_BORDERS` (8,1,1280,820)、主 webview (8,1,1280,820)、账号子 webview (284,57,992,752)（`Muse` 已加载）。
- 功能实测（dist exe 本体）：`rev67w14_dist_live.out` 692 B `32318997f5e209f6…`：`RESULT dialog=True hide_to_tray=True tray_restore=True alt_f4=True minimized_close=True quit=True`（托盘隐藏窗 `tray_icon_app` hwnd 121245552）。

## rev67w15（2026-12-24，VERIFICATION.md 709,242 → 719,965 B）：muse.ai 连接器 / OAuth 弹窗 `window.open('about:blank')` 被拒 → 「无法打开连接页面。请允许弹窗并重试。」

- 需求（boss 截图 2026-12-24 18:05）：Gmail 连接器点「连接」弹出红字 toast「无法打开连接页面。请允许弹窗并重试。」。
- 根因：站点 `window.open("about:blank","_blank")` 预开空白页再 `e.opener=null; e.location.href=d`（`05c8sg7tdrtad.js:1:9023` / `2m7hg9gdb5inj.js:1:17973`）；App `classify_new_window` 只放 http/https/mailto/tel → `about:blank` 被 `Deny` → wry `SetHandled(true)` → `window.open` 返回 `null` → 站点自己弹 popup_blocked toast。
- 改动（2 文件 +78/-3；`rev67w15_diff.patch` 9,455 B `de021a29eda57abe…`；`git diff --check` rc=0）：`main.rs`（62,569 → 62,805 B `af4ed4cf8099319d…`）`classify_new_window` 放行精确 `about:blank`（srcdoc / `about:blank#x` / javascript: / file: 仍 Deny）；`popup_size("about:blank") = 540x720`；新增 `popup_dimensions(url, features.size())`（页面正尺寸优先，否则回退；`0x0` 回退）；builder `.inner_size(width, height)` 放在 `.window_features(features)` 之后 + 初始标题 about:blank → `MuseDesk` + `.on_document_title_changed(...)`（空标题不覆盖）；测试：`new_window_scheme_routing_matches_electron` 加 `about:blank` / `about:srcdoc` / `about:blank#x` 三条，`popup_sizes_mirror_electron` 加 about:blank 540x720，新测试 `popup_dimensions_prefer_the_page_request_and_fall_back_to_electron_sizes`（5 条），`account_window_registers_new_window_handler` 加 6 条源码守卫（共 12 条 `assert!`）；`rust/README.md`（236,104 → 236,209 B `ae7fcdcd3e3ea3ea…`）新增 rev67w15 条目。
- 独立审议：**VERDICT: PASS**（`rev67w15_review.md` 13,349 B `ad25debec54e5e9c…`，首行 `VERDICT: PASS` + 独立签名行）：tauri 2.13.1 / tauri-runtime / wry 0.58.2 API 逐条核对、blob `1c98b55`、`#[cfg(test)]` 截断位置 char 47288、cargo 236 / smoke 469 复算、+13/+36 几何自洽、真机证据与站点源码自洽；1 MEDIUM + 2 LOW + 4 NIT。
- 审议后修正（`rev67w15_patch4.py` 4,554 B `93caa776789ec154…`）：MEDIUM-1 重新生成 `rev67w15_diff.patch`（原 patch 是 18:38:40 撞上 cf.py 变异时抓的，缺 about:blank 分支那一行）；LOW-1 补 `about:blank#x` 拒绝断言；LOW-2 `popup_dimensions` 注释如实（非正回退，正尺寸照做）；N1 注释 / README 改成「每个弹窗都从文档标题改名」；N3 `rev67w15_cf.py` 加 `find(blob) < find("#[cfg(test)]")` 把变异钉在生产半区。未改记录：N2 跨构建外框差、N4 空弹窗标题与主窗同名。
- 证据：`cargo test --workspace --offline` 14 suite **236 passed / 0 failed**（desktop 45）（`rev67w15_cargo.out` 18,837 B `21325ea47e113b8e…`）；`ui_smoke.mjs` **469 passed / 0 failed**（`rev67w15_smoke.out` 24,259 B `c9a85180a099cefc…`）；CF 6 条全 OK（`rev67w15_cf.py` 4,642 B `0139b8525482b02c…` → `rev67w15_cf.out` 1,319 B `aaac854df21efaf5…`，6× `restored_identical=True`，`RESULT ALL OK`）；修复前真机 `rev67w15_muse9.out` 496 B `e077c17d18f813ad…`（`ret:"null"` ×2 + `errLines:["无法打开连接页面。请允许弹窗并重试。"]`）；修复后真机 `rev67w15_musefix2.out` 4,961 B `fb7175441952c1b0…` / 补丁后 `rev67w15_musefix3.out` 4,655 B `2983c01fe3827ef4…`（`ret:"win"` ×2、`errLines:[]`、顶层窗 `('登录 - Google 账号', 1, (0, 0, 553, 756))`、devtools target = accounts.google.com OAuth）；本地 6 场景 `rev67w15_harness2.out` 3,835 B `0d7a0f62f0743438…`（修复前 case2/3 `opened:false`）→ `rev67w15_h2debug.out` 2,203 B `a8abf143a946ab90…` / `rev67w15_h2debug2.out` 2,203 B `194af1204167cdb9…`（修复后 6 案全开：533x676 / 533x676 / 553x756 / 1133x816 / 1133x816 / 433x596，`reports:9`）。
- 中途失败并修正：`--remote-debugging-port=9222` 看不到账号页（子 webview 是独立 WebView2 进程）→ 改 `--remote-debugging-port=0` + 读 `DevToolsActivePort`（主 webview `AppData/Local/com.musedesk.rust/EBWebView/`、账号页 `AppData/Roaming/com.musedesk.rust/accounts/<id>/EBWebView/`）；OS 级 `mouse_event` 点击在 debug exe（dpr 2.0）下点不中 → 改 CDP `Runtime.evaluate(userGesture:true)`；probe.mjs 内部 9 s 定时器在真实 OAuth 加载时超时 → 40 s。
- 未做：OAuth 回调闭环（Google 授权后回 `agent.meta.ai` / 站点 focus 对账 / 站点 `window.close()` 关弹窗）未实测；页面可自定任意正尺寸（与 Electron 一致，无下限）；弹窗仍独立 `WebviewWindow`。

## rev67w15 → dist（2026-12-24，VERIFICATION.md 719,965 → 722,539 B）：分发包按 HEAD 516bd6e 干净重建

- 构建：`rev67w15_clean_build.py` 3,990 B `e146c9c99d4857b2…` 用 `git archive HEAD`（`516bd6e`，151 条目，`rev67w15_src.out` 4,301 B `bc3ceeb14e16ebb7…`）导出到全新目录 `C:/build/muse-desk-w15`，四条 `--remap-path-prefix`（`C:\Users\sfkj` / `C:/Users\sfkj` → `/build/home`；`C:\build\muse-desk-w15` / `C:/build/muse-desk-w15` → `/build/muse-desk`）；`rev67w15_build.log` 8,596 B `115b3e7b7acb08fe…` rc=0 elapsed=170.4s（`in 2m 50s`）→ exe **8,847,872 B `79aeecdcb6faf75e…`**；`rev67w15_clean_build.out` 361 B `c8ecc94a257f2ed4…`；`rev67w15_scan.out` 1,057 B `1dcb1519723f016c…`：10 个 token 全 0。
- dist / 校验：`rev67w15_dist.py` 3,740 B `5642c0b54ca46f2a…` → `rev67w15_dist.out` 951 B `11c953f34eb3850f…`：`dist/MuseDesk/MuseDesk.exe` **8,847,872 B `79aeecdcb6faf75e…`**、`README.txt` 6,068 B `4d144ea723454a09…`（BOM；只改 exe 行的字节数）、`MuseDesk-0.1.0-win-x64.zip` **53,989,605 B `1bd5f4ea1214484f…`**（5 件套 date_time 2026-12-24 18:50:00，testzip 通过，sha 与散件一致）；`rev67w15_verify.py` 2,806 B `69c9b8b2cfa90f0f…` → `rev67w15_verify.out` 1,318 B `f9740b8f72fcb03e…`（zip 5 件一致、exe 干净扫描 0、阳性对照 24 命中、末行 `OK`）。
- 功能实测（dist exe 本体）：`rev67w15_distfix.out` 4,947 B `af5f2ac2d425ad4b…`：`ret:"win"` ×2、`errLines:[]`、弹窗 `('登录 - Google 账号', 1, (0, 0, 553, 756))`、target = accounts.google.com OAuth；`rev67w15_disth2.out` 2,203 B `fe829968e56f5b4a…`：6 案 533x676 / 533x676 / 553x756 / 1133x816 / 1133x816 / 433x596，`reports:9`。
- 文档修正：代码段里引用的 debug 构建日志 `rev67w15_build.log`（346 B）已被干净构建的同名日志覆盖（8,596 B），代码段措辞已改成「debug 构建 rc=0 8.59s，日志被干净构建覆盖」。
## rev67w16（2026-12-25）：muse.ai 文件产出卡片「下载为 Markdown 文件」点了没反应 → 原生另存为 + 页内 toast

- 需求（boss）：「@image#1:Clipboard_Screenshot.png 文件产出，我不能下载，修改一下」，并纠正「在第一个账号 wendy，旁聊里面有下载的」。
- 根因：MuseDesk 没注册 `on_download` → wry 默认 started handler `|_, _| true` 生效 → `SetResultFilePath(Downloads\<name>)` + `SetHandled(true)` → WebView2 自带对话框被抑制，文件静默落进 `Downloads`。
- 修复（`rust/apps/desktop/src/main.rs` 81,697 B `0db757709cba37df…`；`rust/README.md` 238,169 B `771330cacdecf1de…`；`rev67w16_diff.patch` 24,076 B `b4eca2bf2f03837a…`，2 files 414 insertions(+), 1 deletion(-)，`git diff --check` rc=0，`ui/*` 未动）：账号子 webview（owner `"main"`）与弹窗（owner = 弹窗自身 label）都挂 `.on_download`；`Requested` 弹原生 `GetSaveFileNameW`（预填 WebView2 建议名、`{ext} 文件 (*.{ext})` filter、`lpstr_def_ext`、覆盖确认、32,768 单位缓冲保 NUL），取消 → `DOWNLOAD_CANCELLED` + 返回 `false`；`Finished` 里取消静默，否则 `webview.eval` 在发起下载的页面内显示 `#musedesk-download-toast`（`已保存 <path>` / `下载完成` / `下载失败`，6 s 自删）。新单测 `tests::downloads_ask_where_to_save_and_report_where_the_file_went`（29 条断言）。
- 证据：`cargo test --workspace --offline` 14 suite **237 passed / 0 failed**（desktop 46）（`rev67w16_cargo.out` 18,915 B `1302e7279823beff…`）；`ui_smoke.mjs` **469 passed / 0 failed**（`rev67w16_smoke.out` 24,259 B `c9a85180a099cefc…`）；CF **16/16**（`rev67w16_cf.py` 7,824 B `b0c00351e8eb65b9…` → `rev67w16_cf.out` 1,800 B `ac4c0abc0463bbfe…`，`target main.rs 81697 0db757709cba37df`，16× `restored_identical=True`，`RESULT ALL OK`）；真机 `rev67w16_live7.out` 3,181 B `a664759cef8d21e7…`（`#32770 另存为`、`Edit 1001 = laobing-freestyle.md`、`ComboBox = md 文件 (*.md)`、`target exists: True 3184` + markdown 头、页内 toast `已保存 …\Temp\rev67w16_live.md`、`toast main: {"has":false}`；第二次 `WM_CLOSE` 取消 → 不落盘、Downloads 不变、无 toast）。
- 独立审议（三轮全 PASS）：`rev67w16_review.md` 15,983 B `d4a4f2751eaa5049…`（round 1：0/0/0，4 LOW + 4 NIT）→ `rev67w16_review_round2.md` 24,202 B `bb4bbe34f77f0968…`（round 2，patch5 后：0/0/0，3 LOW + 6 NIT）→ `rev67w16_review_round3.md` 13,362 B `7e0f0612468a3dc5…`（round 3，patch7 后：delta 仅 3 处注释、0 非注释行）。已落地：round-1 LOW-1/LOW-2/LOW-4/NIT-1/NIT-2/NIT-3（`patch5` 8,272 B `0966a4f186fa89f2…`）、round-2 LOW-1/LOW-3 文档/NIT-1（`patch7` 1,986 B `59d90cd918aa6805…`）。未改记录：弹窗下载未真机、`DOWNLOAD_CANCELLED` 进程全局、非 Windows 臂无 CI 编译、`is_dir()` 探测、U+2028/9、grep 断言占比。
- 中途失败并修正：① toast 先做在 shell 文档 `#toast`，发现账号子 webview 盖住 `#stage` → `patch3` 恢复 UI 三文件 HEAD 字节，改 `Webview::eval` 页内 toast；② 取消时 wry 仍发 `Finished{success:false}` → `rev67w16_live4.out` 看到 `下载失败` toast → 加 `DOWNLOAD_CANCELLED` 守卫；③ 测试断言因 CRLF 永不匹配 → 测试内 `.replace("\r\n", "\n")`；④ 线程消息列表底部锚定（scrollTop 为负）→ harness 改 `scrollTop -= 500` 上滚；⑤ `rev67w16_live6.out` 因虚拟列表把卡片卸掉 `more rect: null` → `MORE2` 改成同一次 async 求值里上滚查找，`live7` 通过；⑥ CF 首跑 CF2 撞 `LNK1104`（链接器文件锁）→ 脚本对同一条突变重试（最多 3 次，`tries=` 入输出）。
- 未做：PDF「下载为 PDF」是站点 `fs.export`（noise transport）问题，壳内没有该能力，站点自己 toast「未能导出文件」；弹窗（`popup-*`）下载未真机。

## rev67w16 → dist（2026-12-25，VERIFICATION.md 736,207 → 739,000 B）：分发包按 HEAD f122cd9 干净重建

- 构建：`rev67w16_clean_build.py` 3,990 B `1dddab15d62515d2…` 用 `git archive HEAD`（`f122cd9`，151 条目，`rev67w16_src.out` 4,301 B `7cb020264ccfe5c6…`）导出到全新目录 `C:/build/muse-desk-w16`，四条 `--remap-path-prefix`（`C:\Users\sfkj` / `C:/Users/sfkj` → `/build/home`；`C:\build\muse-desk-w16` / `C:/build/muse-desk-w16` → `/build/muse-desk`）；`rev67w16_build.log` 8,596 B `e646c74b07f8314d…` rc=0 elapsed=196.3s（`in 3m 16s`）→ exe **8,882,176 B `9d3d65be22f8c9a9…`**；`rev67w16_clean_build.out` 361 B `62d36834b416b1ac…`；`rev67w16_scan.out` 1,064 B `a559efa25f80288d…`：10 个 token 全 0。
- dist / 校验：`rev67w16_dist.py` 3,740 B `30ab79ae76b86156…` → `rev67w16_dist.out` 951 B `aba2b9f5688df1a3…`：`dist/MuseDesk/MuseDesk.exe` **8,882,176 B `9d3d65be22f8c9a9…`**、`README.txt` 6,068 B `f4e6b59d3e28182b…`（BOM；只改 exe 行的字节数）、`MuseDesk-0.1.0-win-x64.zip` **53,999,584 B `4302897ffd7947b2…`**（5 件套 date_time 2026-12-25 14:40:00，testzip 通过，sha 与散件一致）；`rev67w16_verify.py` 2,806 B `8ced188958c447e0…` → `rev67w16_verify.out` 1,318 B `ef6ddce0c6f2fa94…`（zip 5 件一致、exe 干净扫描 0、阳性对照 24 命中、末行 `OK`）。
- 功能实测（dist exe 本体）：`rev67w16_distlive.out` 2,914 B `322e29caa326cc3c…`：`#32770 另存为`、`Edit 1001 = laobing-freestyle.md`、`ComboBox = md 文件 (*.md)`、`target exists: True 3184`、页内 toast `已保存 C:\Users\sfkj\AppData\Local\Temp\rev67w16_live.md`、`toast main: {"has":false}`；第二次 `WM_CLOSE` → 不落盘、Downloads 不变、无 toast；测试后无残留文件。
