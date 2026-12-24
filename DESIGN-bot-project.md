# MuseDesk Bot & Project 设计稿 v0.1

> 目标：把「账号」降级为基础设施，把「Bot（角色）」和「Project（项目）」升为一等公民。
> 让多个账号能围绕一个项目协作（主从 / 流水线 / 圆桌 / 评审），也能单兵使用。
> 本文档为设计评审稿，不含实现代码；代码片段是接口契约与骨架，不是可运行文件。

---

## 0. 目标与非目标

**目标**
- 账号不再需要逐个「管理」：日常只面对「项目」和「Bot」，账号只在异常（掉登录 / 冷却 / 内存）时冒头。
- 一个项目可挂多个 Bot，支持统一协作（主从 / 流水线 / 圆桌 / 评审），也支持单 Bot 单兵。
- 所有派发、回复、评审、产物都可审计、可回放（append-only 事件日志）。
- 编排逻辑**确定性**、**纯函数可测**，与 Electron 运行时解耦。

**非目标（v1 不做）**
- 不做多账号共享同一个登录会话 / 不做账号池自动注册。
- 不做云端调度，全部本地。
- 不做「让某个 Bot 自己当项目经理去指挥其他 Bot」——编排器在 app 侧。
- 不做 Bot 间自由对话（无边界聊天），只做编排器驱动的结构化拓扑。

---

## 1. 概念模型

```
Account（资源）  登录态 + 站点 + 额度/冷却/健康度 + 进程/视图         ← 系统管
   │ 1:1（v1）
   ▼
Bot（角色）      Account + 角色卡 + 输出约束 + 私有记忆 + 状态          ← 配一次，长期复用
   │ N:M（通过 Project.memberBotIds）
   ▼
Project（项目）  目标 + Brief + Rolling Summary + 拓扑 + 任务板 + 产物 + 事件日志
```

- **Bot 不是有状态的人**：网页 AI 无 API，每次派发都是**新开对话**，人格由编排器在派发时拼进 prompt。
- **一个 Account 同时只服务一个 Bot**（v1 硬约束）：同一账号并发跑两个任务会互相污染会话上下文。Bot 运行中账号加锁。
- **Project 之间共享 Bot 池**：Bot 可被多个 Project 引用，按项目串行排班；同一时刻一个 Bot 只接一个任务。

---

## 2. 数据模型（`src/types.ts` 新增）

### 2.1 Bot

```ts
export type BotId = string;

export type BotRole = 'lead' | 'worker' | 'reviewer' | 'judge' | 'custom';

export interface Bot {
  id: BotId;
  accountId: string;            // 绑定账号；v1 要求 1:1 唯一
  name: string;                 // 展示名，如 "架构师 · 阿墨"
  role: BotRole;
  roleCard: string;             // 角色卡 prompt（职责、口吻、禁止事项）
  outputFormat: string;         // 输出约束，默认 "直接给结果，Markdown，不要客套"
  privateMemory: string;        // 跨项目私有记忆（偏好、教训），人工可编辑
  enabled: boolean;             // 停用后不参与派发
  createdAt: number;
  updatedAt: number;
}
```

### 2.2 Project

```ts
export type TopologyKind = 'solo' | 'star' | 'pipeline' | 'roundtable';

export interface TopologyConfig {
  // star / pipeline 共用：执行链上的 bot 顺序（star 时 [0] 为 lead）
  chain?: BotId[];
  // roundtable：轮流发言成员
  members?: BotId[];
  // 评审者（可选）
  reviewer?: BotId;
  // 每轮最大重做次数
  maxRounds: number;
  // 并行派发的并发上限
  concurrency: number;
  // 单任务超时（毫秒）
  taskTimeoutMs: number;
  // 整个项目的轮数 / 时间预算上限（防跑飞）
  maxDispatches: number;
}

export type ProjectStatus = 'idle' | 'running' | 'paused' | 'completed' | 'failed';

export interface Project {
  id: string;
  name: string;
  brief: string;                // 人写的项目背景（稳定）
  rollingSummary: string;       // 编排器自动更新（每轮压缩）
  goal: string;                 // 本次要达成的目标（人写）
  memberBotIds: BotId[];
  topology: TopologyKind;
  topologyConfig: TopologyConfig;
  status: ProjectStatus;
  requireHumanApproval: boolean; // 派发前是否人工确认（默认 false）
  createdAt: number;
  updatedAt: number;
  completedAt?: number;
}
```

### 2.3 Task（项目任务）

```ts
export type TaskStatus =
  | 'queued'        // 等待派发
  | 'blocked'       // 依赖未满足
  | 'running'       // 已派发，等待回复
  | 'waiting_review'// 等评审
  | 'done'
  | 'failed'
  | 'cancelled';

export interface ProjectTask {
  id: string;
  projectId: string;
  title: string;
  brief: string;                // 本次任务的具体说明
  assigneeBotId: BotId;
  dependsOn: string[];          // 依赖的 taskId
  status: TaskStatus;
  attempt: number;              // 当前尝试次数（从 1 开始）
  maxAttempts: number;          // 默认 2
  inputArtifactIds: string[];   // 注入本次 prompt 的上游产物
  outputArtifactId?: string;
  error?: string;
  createdAt: number;
  startedAt?: number;
  finishedAt?: number;
}
```

### 2.4 Artifact / Event

```ts
export interface Artifact {
  id: string;
  projectId: string;
  taskId: string;
  botId: BotId;
  kind: 'markdown' | 'json' | 'text' | 'file';
  path: string;                 // 相对项目目录，如 artifacts/<taskId>-1.md
  bytes: number;
  preview: string;              // 前 200 字，供列表展示
  createdAt: number;
}

export type ProjectEventType =
  | 'project.created'
  | 'project.started'
  | 'project.paused'
  | 'project.completed'
  | 'task.created'
  | 'task.dispatched'
  | 'task.reply'
  | 'task.reviewed'
  | 'task.retrying'
  | 'task.failed'
  | 'summary.updated';

export interface ProjectEvent {
  id: string;
  projectId: string;
  ts: number;
  type: ProjectEventType;
  taskId?: string;
  botId?: BotId;
  text?: string;                // 摘要文本（完整内容在 artifact）
  data?: Record<string, unknown>;
}
```

### 2.5 运行时（不落盘，进 AppSnapshot）

```ts
export type BotRuntimeStatus = 'idle' | 'busy' | 'cooldown' | 'offline';

export interface BotRuntime {
  botId: BotId;
  status: BotRuntimeStatus;
  currentTaskId?: string;
  accountId: string;
  lastActiveAt?: number;
}

export interface ProjectSummary {
  id: string;
  name: string;
  status: ProjectStatus;
  topology: TopologyKind;
  counts: Record<TaskStatus, number>; // 任务板计数
  updatedAt: number;
}
```

**AppSnapshot 扩展**（向后兼容，新增字段）：

```ts
export interface AppSnapshot {
  // ...现有字段不变
  bots: Bot[];
  botRuntime: Record<BotId, BotRuntime>;
  projects: ProjectSummary[];
}
```

---

## 3. 持久化布局

沿用现有「JSON 配置 + 原子落盘」风格（`store.ts` 的防抖异步原子写），不引入数据库：

```
userData/
  config.json                      # 现有：accounts / settings / contextCards / extensions / ...
  bots.json                        # Bot[]
  projects/
    <projectId>/
      project.json                 # Project
      tasks.jsonl                  # 每行一个 ProjectTask（追加写，最新一行生效）
      events.jsonl                 # append-only 事件日志（可回放）
      summary.md                   # rollingSummary 的落盘副本
      artifacts/
        <taskId>-<attempt>.md      # 每次尝试的回复全文
```

- 启动恢复：`status === 'running'` 的任务在启动时置为 `failed`（`error: 'app restarted'`），由用户/编排器决定是否重试，不静默重跑。
- WebDAV 同步范围：`bots.json` + `project.json`（brief / summary / config）；**不同步** artifacts 与 events（体积大且含完整对话）。
- 所有 JSON 写盘走同一个 `atomicWrite` 工具，350ms 防抖，退出同步 flush（复用现有 ConfigStore 的落盘策略）。

---

## 4. 编排器（核心）

### 4.1 位置

新增 `electron/orchestrator.ts`，运行在 **主进程**，但核心是**纯函数 reducer**，参考 `activityMonitor.ts` 的 `evaluateActivityStep` 风格，不依赖 Electron，可用 vitest 直接测。

```
ProjectRuntime (main, 有副作用)
   ├── 持有 ProjectState（内存）
   ├── 调 reduceProject(state, input) → { state', commands[] }
   ├── 执行 commands：调 viewManager / theater 发送、activityMonitor 探活、落盘 artifact
   └── 把事件推给渲染层（project:updated / project:event）
```

### 4.2 纯 reducer 契约

```ts
export type ProjectInput =
  | { kind: 'user:start'; now: number }
  | { kind: 'user:pause'; now: number }
  | { kind: 'user:resume'; now: number }
  | { kind: 'user:addTask'; task: ProjectTask }
  | { kind: 'user:retryTask'; taskId: string; now: number }
  | { kind: 'tick'; now: number }                       // 每 1s 由 runtime 调
  | { kind: 'reply'; taskId: string; text: string; now: number }
  | { kind: 'reply:timeout'; taskId: string; now: number }
  | { kind: 'review'; taskId: string; verdict: 'pass' | 'revise'; note?: string; now: number };

export type Command =
  | { type: 'dispatch'; taskId: string; botId: BotId; prompt: string }
  | { type: 'awaitReply'; taskId: string; botId: BotId; timeoutMs: number }
  | { type: 'cancelAwait'; taskId: string }
  | { type: 'saveArtifact'; taskId: string; botId: BotId; text: string }
  | { type: 'appendEvent'; event: Omit<ProjectEvent, 'id' | 'ts'> }
  | { type: 'updateSummary'; text: string }
  | { type: 'notify'; level: 'info' | 'success' | 'error'; message: string }
  | { type: 'requestReview'; taskId: string; reviewerBotId: BotId; prompt: string };

export function reduceProject(
  state: ProjectState,
  input: ProjectInput
): { state: ProjectState; commands: Command[] };
```

**约定**
- reducer 不读时钟、不发 IPC、不碰 DOM；`now` 由 input 带入。
- 每次 `reduceProject` 返回的命令由 `ProjectRuntime` 逐条执行；执行结果作为下一个 input 回流。
- 状态机非法转换直接忽略并记 `console.warn`，不抛异常打断运行时。

### 4.3 派发管线（runtime 侧执行 `dispatch` 命令）

```
1. 检查：bot.enabled、账号未冷却、bot 锁空闲、项目并发 < concurrency
2. 取账号视图：viewManager 确保账号视图存在（后台隐藏也可，不抢焦点）
3. 新开对话：theater 同款「新开旁聊/新对话」流程（避免历史污染）
4. 组装 prompt：assemblePrompt(bot, project, task, artifacts)  ← §5
5. 填入并发送：复用 theater:send-text 的 composer 写入 + 发送
6. 等待完成：复用 activityMonitor 探活（evaluateActivityStep），
   超时阈值 = taskTimeoutMs（默认 180s），硬上限 10 分钟
7. 抓取回复：theater:extract-reply 同款提取 → 回传 { kind: 'reply' }
8. 落盘 artifact → appendEvent(task.reply) → 推进后续任务 / 汇总
```

- 同一 `botId` 一把锁：`botLocks: Map<BotId, taskId>`；锁未释放时新任务在 `queued` 等待。
- 账号 `cooldownUntil > now` 时跳过该 Bot 的派发（任务保持 `queued`，到点由 `tick` 重新调度）。
- 所有等待都基于 `tick` 轮询 + 事件，不用 `setTimeout` 长挂（防止窗口隐藏被降频后失灵）。

### 4.4 拓扑展开

| 拓扑 | 初始任务生成 | 推进规则 |
|---|---|---|
| `solo` | 用户手建任务 | 完成即 `done` |
| `star` | Lead Bot 把 `goal` 拆成 JSON 任务列表（解析失败→退回模板/人工建） | workers 任务 `dependsOn` 并行；全部 done 后给 Lead 一个「汇总任务」 |
| `pipeline` | 按 `chain` 生成串联任务，后一个 `dependsOn` 前一个 | 链尾 `done` 即项目 `completed` |
| `roundtable` | 生成 N 轮发言任务，每轮每人一个，`dependsOn` 上一轮 | `maxRounds` 到顶或全员达成共识标记 → `completed` |

**Lead 拆解 prompt 约定**（要求返回 JSON，编排器做 schema 校验，失败重试 1 次后退回人工）：

```json
{
  "tasks": [
    { "title": "…", "brief": "…", "assigneeRole": "worker|reviewer", "dependsOn": [] }
  ]
}
```

### 4.5 超时 / 重试 / 预算

- 单任务：`taskTimeoutMs` 超时 → `reply:timeout` → `attempt < maxAttempts` 则 `retrying` 重派（新开对话），否则 `failed`。
- 项目级：`maxDispatches` 达上限 → 项目 `paused` 并 `notify:error`，需人工 `resume`（防死循环烧额度）。
- 取消：`user:pause` 立即停派新任务，在跑任务等回复返回或超时后置 `cancelled`。

---

## 5. 上下文与记忆

### 5.1 分层

| 层 | 来源 | 生命周期 | 进 prompt 方式 |
|---|---|---|---|
| `project.brief` | 人写 | 项目级，稳定 | 全量 |
| `project.rollingSummary` | 编排器每轮压缩 | 项目级，滚动 | 全量（上限 2000 字） |
| `Artifact` | Bot 回复落盘 | 项目级，全量 | 只注入 `task.inputArtifactIds`，单条截断 4000 字 |
| `bot.roleCard` | 人写 | Bot 级，跨项目 | 全量 |
| `bot.privateMemory` | 人写/事后补 | Bot 级，跨项目 | 全量（上限 1000 字） |

### 5.2 Prompt 组装模板（`assemblePrompt`）

```
# 你的角色
{bot.roleCard}

# 项目背景
{project.brief}

# 当前进展（自动汇总）
{project.rollingSummary}

# 上游产出
{artifact 1..n，各截断 4000 字，超出标 "…(truncated)"}

# 本次任务
标题：{task.title}
说明：{task.brief}

# 输出要求
{bot.outputFormat}
```

### 5.3 Rolling Summary 更新

- 任务 `done` 后：把「任务标题 + 回复前 500 字」追加到 `rollingSummary`，超过 2000 字时从头截断并保留最近 3 条。
- 可选增强（v2）：派发给 `lead` Bot 做一次压缩改写（走同一条派发管线，只是不进任务板）。

---

## 6. IPC 与 preload 扩展

命名沿用现有 `domain:verb` 风格；渲染层只通过 `window.museDesk` 调用。

### 6.1 新增通道

| 通道 | 入参 | 返回 | 说明 |
|---|---|---|---|
| `bot:create` | `BotDraft` | `Bot` | 新建 Bot（校验 accountId 未被占用） |
| `bot:update` | `id, Partial<Bot>` | `void` | 改角色卡 / 名称 / 输出约束 / 记忆 |
| `bot:delete` | `id` | `void` | 有项目引用时拒绝（需先解绑） |
| `project:create` | `ProjectDraft` | `Project` | 新建项目 |
| `project:update` | `id, Partial<Project>` | `void` | 改 brief / goal / 拓扑 / 成员 |
| `project:delete` | `id` | `void` | 删除项目目录（运行中拒绝） |
| `project:start` | `id` | `void` | 启动编排 |
| `project:pause` | `id` | `void` | 暂停 |
| `project:resume` | `id` | `void` | 继续 |
| `project:get-detail` | `id` | `ProjectDetail` | `{ project, tasks, artifacts, events }`（分页/最近 200 条） |
| `task:add` | `projectId, TaskDraft` | `ProjectTask` | 手动加任务 |
| `task:retry` | `projectId, taskId` | `void` | 失败任务重试 |
| `task:cancel` | `projectId, taskId` | `void` | 取消任务 |
| `artifact:read` | `artifactId` | `string` | 读产物全文 |
| `artifact:reveal` | `artifactId` | `void` | 在文件管理器中显示 |

### 6.2 推送订阅（主进程 → 渲染层）

| 通道 | 载荷 | 说明 |
|---|---|---|
| `project:updated` | `ProjectSummary` | 计数 / 状态变化时推送（合帧） |
| `project:event` | `ProjectEvent` | 新事件（时间线追加） |
| `project:task-updated` | `ProjectTask` | 任务状态变化 |
| `bot:runtime-updated` | `BotRuntime` | Bot 忙/闲/冷却变化 |

### 6.3 preload 增量（`MuseDeskAPI` 新增方法）

```ts
createBot(draft: BotDraft): Promise<Bot>;
updateBot(id: string, patch: Partial<Bot>): Promise<void>;
deleteBot(id: string): Promise<void>;
createProject(draft: ProjectDraft): Promise<Project>;
updateProject(id: string, patch: Partial<Project>): Promise<void>;
deleteProject(id: string): Promise<void>;
startProject(id: string): Promise<void>;
pauseProject(id: string): Promise<void>;
resumeProject(id: string): Promise<void>;
getProjectDetail(id: string): Promise<ProjectDetail>;
addTask(projectId: string, draft: TaskDraft): Promise<ProjectTask>;
retryTask(projectId: string, taskId: string): Promise<void>;
cancelTask(projectId: string, taskId: string): Promise<void>;
readArtifact(artifactId: string): Promise<string>;
onProjectUpdated(cb: (p: ProjectSummary) => void): () => void;
onProjectEvent(cb: (e: ProjectEvent) => void): () => void;
onProjectTaskUpdated(cb: (t: ProjectTask) => void): () => void;
onBotRuntimeUpdated(cb: (r: BotRuntime) => void): () => void;
```

---

## 7. 界面设计（草图）

### 7.1 侧边栏：两个分区

```
┌──────────────────────────┐
│ [ 项目 ] [ 账号 ]         │ ← 顶部 segment，默认「项目」
├──────────────────────────┤
│ ▸ 品牌官网改版      ● 运行 │
│   2/5 任务 · 主从          │
│ ▸ 周报生成          暂停   │
│ ▸ 竞品调研          完成   │
│ ＋ 新建项目               │
└──────────────────────────┘

「账号」分区保持现状（头像/分组/休眠），只是默认不展开；
掉登录 / 冷却 / 内存异常时在标题栏出小红点。
```

### 7.2 项目主视图（`ProjectView`，替换中间 stage 区域的浮层或独立路由页）

```
┌──────────────────────────────────────────────────────────────┐
│ 品牌官网改版   [主从 ▾]  [▶ 开始] [⏸]  需人工确认 ☐           │
├──────────────────────────────────────────────────────────────┤
│ 目标：给官网写一版新首页文案，并给出 3 条改版建议              │
│ 成员： ● 架构师·阿墨(Lead)  ● 文案·小满  ● 审稿·K              │
├───────────────────┬──────────────────────────────────────────┤
│ 任务板             │ 活动流                                    │
│ ┌────┬────┬────┐  │ 14:02 派发 T1 → 架构师·阿墨               │
│ │排队│进行│待审│  │ 14:03 回复 T1 已收 (2.1KB)                │
│ │ T3 │ T2 │ T1 │  │ 14:03 T2 开始执行                          │
│ └────┴────┴────┘  │ 14:05 评审 T1 通过                        │
│ 完成 / 失败       │ 14:05 Summary 已更新                       │
├───────────────────┴──────────────────────────────────────────┤
│ 产物： T1-1.md  T1-2.md  T2-1.md   [在文件夹中显示]            │
└──────────────────────────────────────────────────────────────┘
```

- 任务卡点开 → 抽屉：任务说明、派发 prompt 全文、回复全文、attempt 列表、重试/取消按钮。
- 活动流支持按 Bot 过滤。
- 顶栏在项目运行时显示「Bot 自动化中」，不抢前台焦点；想围观就点账号头像。

### 7.3 Bot 编辑器（模态，`BotEditorModal`）

```
名称 [架构师·阿墨        ]
绑定账号 [阿墨 (muse.ai) ▾]   ← 已被其他 Bot 绑定的账号置灰
角色 [主从 · Lead ▾]
角色卡
┌────────────────────────────────────────────┐
│ 你是项目的架构负责人。只输出结论和取舍，   │
│ 不写客套话；给方案时按「方案/代价/风险」   │
│ 三段式。                                   │
└────────────────────────────────────────────┘
输出要求 [直接给结果，Markdown ▾]
私有记忆
┌────────────────────────────────────────────┐
│ 用户偏好 TypeScript，不要过度工程化。      │
└────────────────────────────────────────────┘
[试跑一句]  [取消] [保存]
```

### 7.4 状态指示

- 侧边栏「项目」卡片右上角：运行中绿点、暂停黄点、完成灰点、失败红点。
- 「账号」分区里被 Bot 占用的账号头像加一圈呼吸描边 + 小 `BOT` 角标。
- 托盘角标：运行中项目数；完成/失败走现有系统通知通道（复用 `notify`）。

### 7.5 i18n

`src/i18n.tsx` 新增 `project.*` / `bot.*` 两个命名空间，中英双语；不硬编码文案。

---

## 8. 文件清单（新增 / 修改）

```
新增
  electron/orchestrator.ts        # reduceProject 纯函数 + 状态机
  electron/projectRuntime.ts      # 命令执行器：viewManager / theater / activityMonitor 接线
  electron/projectStore.ts        # bots.json + projects/<id>/ 读写（复用原子落盘）
  src/components/ProjectView.tsx
  src/components/ProjectList.tsx
  src/components/TaskBoard.tsx
  src/components/TaskDrawer.tsx
  src/components/BotEditorModal.tsx
  src/components/ProjectCreateModal.tsx
  src/orchestrator/prompt.ts      # assemblePrompt / 截断 / 模板（与 electron 共用，放 src 层纯函数）

修改
  src/types.ts                    # §2 类型 + AppSnapshot 扩展 + MuseDeskAPI 扩展
  electron/preload.ts             # §6 通道订阅与调用
  electron/main.ts                # 注册 IPC handler、启动 ProjectRuntime
  electron/store.ts               # 新增 bots 持久化（或独立 projectStore 读同一目录）
  src/App.tsx                     # 侧边栏分区切换、ProjectView 挂载
  src/components/Sidebar.tsx      # 「项目 / 账号」segment
  src/i18n.tsx                    # 新文案
  electron/webdavSync.ts          # 可选：同步 bots.json + project.json（不同步 artifacts）
```

---

## 9. 里程碑与验收标准

### M0 · Bot 角色卡（0.5–1 天）
- 类型 + `bot:*` IPC + `bots.json` 持久化 + `BotEditorModal`。
- **验收**：新建 Bot 绑定账号 → 重启应用仍在；同一账号不能被两个 Bot 绑定（返回明确错误）。

### M1 · 项目壳 + 单兵派发（1–2 天）
- `Project` CRUD、任务手动添加、`solo` 拓扑、派发管线跑通、产物落盘、事件时间线。
- **验收**：建项目 → 加一个任务 → 点开始 → Bot 账号自动新开对话并发送 → 回复完成后 `artifacts/<taskId>-1.md` 有全文、任务变 `done`、活动流出现 `task.dispatched` / `task.reply` 两条事件。
- **降级**：抓取失败时任务置 `failed`，抽屉里显示错误并可一键重试；不静默吞掉。

### M2 · 主从拓扑 + Rolling Summary（2–3 天）
- Lead 拆任务（JSON schema 校验 + 失败回退人工建任务）、workers 并发（上限 `concurrency`）、Lead 汇总任务、`rollingSummary` 自动更新。
- **验收**：`goal` 一句话 → 自动生成 ≥2 个任务 → 并行派发给不同 Bot → 汇总产物生成 → `summary.md` 含每任务一行摘要。

### M3 · 评审环 + 预算/超时（1–2 天）
- `reviewer` 判定 `pass|revise`，`revise` 回炉（`maxRounds` 上限）；`maxDispatches` 预算；`taskTimeoutMs` 重试策略；通知。
- **验收**：构造一次 `revise` → 任务 `attempt=2`、重新派发；`maxRounds` 用尽后任务 `failed` 且项目 `paused` 并发系统通知。

### M4 · 流水线 / 圆桌 + 适配器层（后续）
- `pipeline` / `roundtable` 复用 M2/M3 的 reducer 分支；站点适配器层（`adapters/*.json`）把选择器从 `theater.ts` / `activityMonitor.ts` 抽出。
- **验收**：新增一个站点仅改 JSON，不改 TS。

---

## 10. 风险与对策

| 风险 | 影响 | 对策 |
|---|---|---|
| DOM 自动化选择器漂移 | 派发 / 抓取失败 | 适配器层；每站点能力位 `supportsAutoSend / supportsExtract`；不支持时任务转人工确认 |
| 抓回复正文不完整（流式、代码块） | 产物缺段 | 完成判定复用 `evaluateActivityStep`（等 `stableTicks` 稳定）；产物落盘前校验最小长度 |
| 账号并发导致上下文互串 | 答案污染 | v1 一账号一 Bot + Bot 锁；派发前强制新开对话 |
| 无限循环 / 烧额度 | 账号冷却 | `maxRounds`、`maxDispatches`、`taskTimeoutMs` 三重上限；超限 `paused` + 通知 |
| 账号掉登录 | 任务失败 | 派发前检查 `authExpired`；失败事件里标 `auth_expired`，引导重新登录后一键重试 |
| 应用崩溃 / 重启 | 任务卡在 `running` | 启动时把 `running` 置 `failed('app restarted')`；事件日志可回放定位 |
| 记忆膨胀 | 上下文超限 | 分层截断：summary ≤2000 字、单 artifact ≤4000 字、私有记忆 ≤1000 字 |

---

## 11. 兼容与迁移

- 现有 `Account` 结构**不变**；Bot 单向引用 `accountId`，不往 Account 上加字段。
- 现有分组 / 休眠 / 冷却 / 分屏 / 迷你窗 / 快捷键全部保留；`solo` 之外的功能全部是新增。
- `AppSnapshot` 只新增字段，旧渲染代码可忽略。
- 配置导入导出：`exportConfig / importConfig` 需要带上 `bots.json`（项目目录默认不带，单独「导出项目」）。
- schema 版本号：`bots.json` 写 `{ "schemaVersion": 1, "bots": [...] }`，方便以后迁移。

---

## 12. 待拍板的问题

1. **Lead 拆任务**用哪个 Bot：单独指定（`topologyConfig.chain[0]`），还是临时借一个空闲账号？建议前者，简单可控。
2. **评审失败回炉**时是否保留失败尝试的产物：建议保留（`artifacts/<taskId>-<attempt>.md`），事件里可回看。
3. **项目并发度**默认值：建议 `concurrency = 2`、`maxRounds = 2`、`maxDispatches = 12`、`taskTimeoutMs = 180000`。
4. **产物全文**是否进 WebDAV：建议不进（体积 + 含完整对话），只同步 brief / summary / 配置。
5. **Bot 名与账号名**：允许不同（Bot 是角色，账号是资源）；侧边栏账号区仍显示账号原名。

---

## 13. Graph 画布与多账号池（v0.2 追加）

> 承接「云电脑是黑盒 worker，桌面端只做调度」这一前提：`TopologyConfig` 泛化为 `Graph`（节点 + 类型化端口 + 边），
> `reduceProject` 降为节点级 `reduce_graph`，ComfyUI 式画布（无限画布 / 拖拽连线 / 队列 / 缓存）成为项目执行的主界面。
> 本节先落 11 条顺着思路的补充建议，再给最优先的 3 条（画像 / 输出契约 / failover）的接口。

### 13.1 能力画像（BotProfile）——分流从「谁空闲」升级为「谁合适」

```rust
// 对应 Rust: crates/musedesk-core/src/pool.rs
pub struct WorkerProfile {
    pub bot_id: Id,
    pub account_id: Id,
    pub model: Option<String>,        // 从页面/账号备注同步
    pub strengths: Vec<String>,       // 如 ["code", "copywriting", "research"]
    pub tasks_done: u32,
    pub tasks_failed: u32,
    pub avg_latency_ms: u64,
    pub last_used_at: i64,
    pub cooldown_until: Option<i64>,
    pub auth_expired: bool,
    pub enabled: bool,
    pub session_key: Option<String>,  // 亲和键：同一对话线程粘同一账号
}
```

`bot.pool` 选人：`就绪过滤 → 亲和优先 → 打分取最小 → fanout 取前 N`。
`score = (1 − success_rate) × 100 + 缺少指定 strength 时 +50 + 最近 5 分钟用过 +10 + 延迟分钟数 × 0.5`，同分按 `bot_id` 升序保证确定性。
任务完成后 `record_outcome(profile, ok, latency_ms, now)` 回写成功率。

### 13.2 装备一致（先齐装备，再谈协作）

`extensions.ts` 的「技能 & MCP 共享中心」升级为项目启动 preflight：校验池内每个账号是否装了同一版 skill / MCP / 角色卡，缺失自动同步，不齐不让 `project:start`。所有账号共享同一份「规范」作为项目级 `ContextCard`（编码规范、写作风格、术语表）。

### 13.3 输出契约（给黑盒云电脑定标准接口）

角色卡末尾强制约定回复结尾：

```
## ARTIFACT
- status: DONE | NEEDS_INPUT | BLOCKED
- files: src/a.ts, src/b.ts
```diff
（如有代码改动，给出 unified diff）
```
```

解析器 `parse_output_contract(text) -> OutputContract { status, files, diff, body, raw }` 落在 `musedesk-core::contract`；
`status` 直接驱动 `branch.if` 与 `human.gate`，`diff` 交给 `human.gate` 审批后本地 `git apply`。没有契约，抓回来的回复是一坨自然语言，图跑不下去。

### 13.4 本地仓库是唯一事实源（SoT）

项目目录（本地 git 仓库）是 SoT，云电脑只产出 patch：派发时按模块把相关文件打包注入（`loop.map` 按模块分发），回复产出 unified diff → `human.gate` → 本地 `git apply`。不指望云电脑之间共享文件系统——它们本来就是隔离的。

### 13.5 画布要能「接管」和「反哺」

- 节点运行中点开可看到背后账号的实时页面，想插嘴直接接管打字；
- 手动聊出满意结果，一键「存为节点 / 存为子图模板」；
- 每个节点显示「哪个账号在跑、跑了多久、第几次尝试」。

### 13.6 黑板（Blackboard）比滚动摘要更适合多账号

项目级结构化共享区：`decisions`（决策记录）、`interfaces`（接口契约）、`glossary`（术语表）、`changed_files`（已改文件清单）。
节点声明 `config.reads = ["decisions", "interfaces"]` / `config.writes = ["changed_files"]`，调度器只注入它需要的 key，省 token、少污染。

### 13.7 Failover（失败自动换人）

云电脑掉线 / 账号冷却 / 回复超时 → 池子把任务转给下一个合适账号重跑，而不是整个图卡死。
账号级熔断：连续 N 次失败暂时摘除（`cooldown_until = now + backoff`），节点级 `attempt < max_attempts` 重试。**多账号最大的价值之一就是互为备份**。

### 13.8 断点续跑

事件日志 + `GraphState` 快照落盘；重启后：已完成节点缓存命中直接跳过，运行中节点标 `failed('app restarted')` 可重试。配合内容哈希缓存，重跑只跑脏节点。

### 13.9 触发器让「项目理念」变成自动化

`trigger.schedule`（每天 9 点跑日报图）、`trigger.watch`（文件夹丢进一个文件就自动跑）、`trigger.http`（本地起小 HTTP 端口接 webhook，如 GitHub push、邮件）。画布从「工具」变成「值班的团队」。

### 13.10 安全闸：不可信输出不能直接碰本机

Bot 输出是不可信内容（云电脑里可能被网页内容带偏）。凡产生本机副作用的节点——写文件、apply patch、执行命令——必须走 `human.gate` 或路径白名单 + 沙箱目录。

### 13.11 把现有能力直接变成内置节点

| 现有模块 | 内置节点 |
|---|---|
| `theater.ts` | `roundtable` 圆桌子图 |
| `BroadcastBar` / `broadcast:send` | `bot.pool`（fanout > 1） |
| `HandoffModal` / `handoff:execute` | 上下文传递（artifact 注入） |
| `extensions.ts` | 装备同步 preflight 节点 |
| `activityMonitor.ts` | 节点完成判定（`evaluateActivityStep` 移植为 `core::activity`） |
| `profileSync.ts` | `input.file` / 下载回传节点 |
| `quickCapture.ts` | `input.text` / 截屏输入节点 |

### 13.12 优先级

先做 **13.1 画像 + 13.3 输出契约 + 13.7 failover**（决定分流靠不靠谱），画布 UI 与触发器后置。

---

## 14. Rust 重写架构（v0.2 追加，Tauri 2 + Rust workspace）

> 决策：Fork 仓库 `wendu121/muse-desk` 内新增 `rust/` 平行目录，**主进程逻辑用 Rust 重写**，前端 React 保留并逐步迁移到 Tauri 2 壳；原 Electron/TS 代码保留做 parity 参照，直到 Rust 版功能对齐。

### 14.1 为什么是 Rust + Tauri

- 多账号 = 多个 WebView + 大量调度/解析/哈希，Rust 单二进制、内存占用低，图调度与缓存天然适合强类型状态机（非法状态编译期挡掉）。
- 纯函数 reducer / 解析器 / 调度器可在 `cargo test` 下无头测试（当前仓库零测试）。
- Tauri 2 用系统 WebView（Windows WebView2 / macOS WKWebView），比 Electron 打包体积与内存都小。

### 14.2 Workspace 布局

```
rust/
  Cargo.toml                      # workspace
  crates/
    musedesk-core/                # 【已落地】纯领域：domain / graph / pool / contract / prompt
    musedesk-store/               # 后续：持久化（bots.json、projects/<id>/、WebDAV、SQLite FTS5）
    musedesk-runtime/             # 后续：tokio 调度器、账号 WebView 管理、站点适配器、派发管线
    musedesk-app/                 # 后续：Tauri 2 commands / 窗口 / 托盘 / 快捷键 / 更新
    musedesk-cli/                 # 后续：无头跑图（CI / 测试 / 脚本）
```

`musedesk-core` 已落地内容：

| 模块 | 内容 |
|---|---|
| `domain.rs` | `Bot` / `BotRole` / `Project` / `Graph` / `Node` / `NodeKind` / `Edge` / `PortRef` / `Task` / `Artifact` / `ProjectEvent` / `ProjectStatus` |
| `graph.rs` | `validate`（重复 id / 悬空边 / 端口类型不匹配 / 环检测）、`topo_order`、`GraphState` / `NodeRun` / `NodeState`、`GraphInput`、`Command`、`reduce_graph`（纯函数）、`cache_key`（FNV-1a 内容哈希） |
| `pool.rs` | `WorkerProfile`、`PoolConfig`、`pick_worker` / `pick_workers`（亲和 → 就绪 → 打分 → fanout）、`record_outcome` |
| `contract.rs` | `parse_output_contract`（`## ARTIFACT` 块 → status / files / diff / body） |
| `prompt.rs` | `assemble_prompt`（角色卡 / brief / summary / artifacts / 任务 / 输出契约，带分层截断：summary 2000、artifact 4000、memory 1000 字符） |
| `store.rs` | `Store`：`bots.json`（`{schemaVersion, bots}`）、`projects/<id>/{project.json, tasks.jsonl, events.jsonl, summary.md, artifacts/}`，原子写（临时文件 + rename） |

### 14.3 Electron → Rust 模块映射

| 现 Electron/TS | Rust 目标 |
|---|---|
| `electron/store.ts` | `musedesk-store`（JSON 原子写） |
| `electron/viewManager.ts`（78KB） | `musedesk-runtime::view_manager`（每账号一个 WebView + 独立 data dir） |
| `electron/theater.ts` | `musedesk-runtime::theater`（发送 / 新开旁聊 / 提取回复） |
| `electron/activityMonitor.ts` | `musedesk-core::activity`（纯函数 `evaluate_activity_step` 原样移植） |
| `electron/profileSync.ts` | `musedesk-runtime::profile` |
| `electron/extensions.ts` | `musedesk-runtime::extensions` + 装备 preflight |
| `electron/webdavSync.ts` | `musedesk-store::webdav`（scrypt + AES-256-GCM） |
| `electron/quickCapture.ts` | `musedesk-app` 全局快捷键 + 截图窗口 |
| `electron/updater.ts` | `tauri-plugin-updater` |
| `electron/privacy.ts` | `musedesk-app::privacy`（PIN / 空闲锁屏） |
| `electron/menu.ts` | Tauri menu / tray |
| `electron/main.ts` IPC | Tauri `#[tauri::command]`，通道命名保持 `domain:verb` |

### 14.4 多账号隔离映射（关键）

| Electron | Tauri 2 |
|---|---|
| `persist:muse-acct-<id>` partition | 每账号一个 `WebviewBuilder` + `Window::add_child`（主窗子 webview，`unstable`），Windows/Linux 用 `data_directory(<userData>/accounts/<id>)`，macOS 用 `data_store_identifier` |
| `webContents.setUserAgent` | `WebviewBuilder::user_agent` |
| 账号级 `proxyUrl` | `WebviewBuilder::proxy_url`（或全局代理 + 例外） |
| `preload.ts` 注入 | `initialization_script`（账号页面内探针）+ `eval` |
| `BrowserWindow` 主壳 | 主窗口承载 React 前端（Vite 构建产物） |
| 全局快捷键 / 托盘 / 单实例 | `tauri-plugin-global-shortcut` / Tauri tray / `tauri-plugin-single-instance` |

### 14.5 迁移阶段（每阶段可独立验收）

- **P0（本次已落地）**：`musedesk-core` 纯领域 crate + `cargo test` 全绿（graph reducer、pool 调度、输出契约、prompt 组装、store 原子写）。
- **P1**：Tauri 2 壳 + 多账号 WebView（隔离 data dir / UA / proxy）+ 账号列表/切换/休眠，对齐现 Electron 版最小可用。
- **P2**：逐项移植 theater / broadcast / handoff / extensions / webdav / quickCapture / 更新。
- **P3**：`musedesk-runtime` 图执行器接上 `musedesk-core`，Bot/Project CRUD + 单兵派发（对应 §9 M0/M1）。
- **P4**：画布 UI（节点/连线/队列/缓存状态）+ `bot.pool` + `human.gate` + 触发器；发 v2.0。

### 14.6 兼容策略与风险

- 原 TS 代码与 `rust/` 并存，`package.json` 与 `release.yml` 暂不动，避免影响现有 v1.x 发布；Rust 版成熟后切默认构建。
- 风险 1：WebView2 多账号 `data_directory` 行为需在 Windows 实测（登录态隔离、下载目录）。
- 风险 2：Tauri `initialization_script` 与 Electron preload 的 API 差异（无 `ipcRenderer`，改 `window.__TAURI__` 事件）。
- 风险 3：Windows 缺 MSVC 链接器时 Rust 构建会失败 → 需装 VS Build Tools（或切 `x86_64-pc-windows-gnu` 工具链）。
- 风险 4：DOM 自动化选择器漂移 → 适配器层（`adapters/*.json`）优先于硬编码，见 §13.11。
