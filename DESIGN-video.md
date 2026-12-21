# MuseDesk 画布出视频设计稿 v0.1

> 目标：把「画布出视频」做成 muse2api 级别的异步任务架构（提交 → 轮询 → 落盘 → 可恢复 → 可取消），
> 并把画布连线从「点选式」升级为「拖拽式」，且**连线几何与视频画幅都不变形**。
> 本文档为设计评审稿，不含实现代码；代码片段是接口契约与骨架，不是可运行文件。

---

## 0. 目标与非目标

**目标**

- 画布新增视频节点族：`video_generate`（站点异步任务生成，主）与 `video_compose`（本地 ffmpeg 合成，辅）。
- 架构对齐 muse2api 的分层：**driver 抽象**（mock 离线可测 / webview 真站 / http 预留）、**任务状态机**（queued → processing → completed/failed）、**超时 / 过载重试 / 重启标 interrupted**、**媒体落盘**。
- 画布**拖拽连线**：出端口按下 → ghost 贝塞尔曲线跟随 → 悬停合法入端口高亮 → 松开成边；入 → 出反向同样；不合法即时红显；保留点选回退与 Esc 取消。
- 「不变形」：连线锚点永远取**端口元素**（不是卡片中心），拖线过程节点不位移；视频按 **9:16 / 16:9 原生画幅**记录、展示与合成，任何环节不做拉伸。

**非目标（v1 不做）**

- 不引入 HTTP 服务端 / OpenAI 兼容 API —— 那是 muse2api 的形态；桌面端用「图节点 + Tauri 命令 + 项目事件流」替代它的 routes + SSE。
- 不新增需要联网拉取的 crate（cargo 离线），不内置 ffmpeg 二进制（探测 PATH，缺失时节点报明确错误）。
- 不做画布缩放 / 平移（缩放会让连线锚点坐标换算复杂化，另立设计）。
- 不新建账号池调度器：复用现有 `bots.rs` / `account.rs` + `account_turn_lock`（每号串行，等价 muse2api 的每号并发上限 = 1）。

---

## 1. muse2api 架构 → MuseDesk 映射表

| muse2api 层 | 职责 | MuseDesk 对应（现有 / 新增） |
| --- | --- | --- |
| `api/`（routes · validation · auth · SSE） | `POST /v1/videos`、`GET /v1/videos/{id}`、`GET /v1/media/{file}` | 图节点 `video_generate`（一次 `run` 内完成 submit+poll+download）；Tauri 命令 `video_tasks` / `video_cancel`；项目事件 `node.video_task` 顶替 SSE（`bot_cmds.rs::emit_report` 已有事件流） |
| `services/` Gateway | 选号、failover、busy 重试 | executor 的 `run_video`：选号 = 节点 `config.botId` → `bot.accountId`；过载重试 `busyRetries` |
| `services/` TaskManager | 后台任务表、progress、重启后标 `interrupted` | 新增 `musedesk-runtime/src/video.rs`：`VideoTaskStore`（`projects/<id>/video/tasks.json`）+ `recover_interrupted()` |
| `accounts/` | 池：lru/round_robin/affinity、并发上限、失败冷却、续期 | 现有 `bots.rs` / `account.rs` + `account_turn_lock`（`bot_cmds.rs:1034`）；视频节点按 botId 绑号，不新建池 |
| `core/` | 模型别名、prompt 转换、媒体存储 | `catalog.rs` 的 `default_config`；`store.rs` 新增二进制 artifact 写读 |
| `drivers/` | `MuseDriver`：mock / browser(CDP) / http | 新 trait `VideoDriver`：`MockVideoDriver`（runtime 内，测试）/ `WebviewVideoDriver`（desktop，`eval_value` 驱动现有账号 webview，`theater_cmds.rs:36`）/ `HttpVideoDriver` 预留 |
| `upstream/` | muse.ai URL、cookie 名、session API | 新文件 `apps/desktop/src/video_site.rs`：全部选择器 / URL / JS 片段集中一处（站点改版只改这一个文件，带 `SITE_SCRIPT_VERSION`） |

**muse2api 环境参数 → 本设计默认值**

| muse2api env | 值 | MuseDesk 对应 |
| --- | --- | --- |
| `MUSE2API_VIDEO_TIMEOUT` | 600 s | `config.timeoutSec` 默认 600 |
| `MUSE2API_BUSY_RETRIES` | 3 | `config.busyRetries` 默认 3 |
| `MUSE2API_CONCURRENCY` | 2 | 每号 1（`account_turn_lock`），不做全局池 |
| 时长 | 5 / 6 / 8 / 10 s | `config.durationSec ∈ {5,6,8,10}` |
| 画幅 | 9:16 / 16:9 | `config.aspect ∈ {"9:16","16:9"}` |
| 参考图 | 单张首帧 或 `images` 多张（第一张为主起始画面） | `firstFrame: Text`（单张）+ `refImages: Json`（数组，最多 `maxRefImages`） |

---

## 2. 数据模型

### 2.1 节点 `video_generate`

```
inputs:  prompt: Text（必填；未连线时用 config.prompt 兜底）
         firstFrame: Text（本地图片路径 / data URL / artifact 名）
         refImages: Json（字符串数组，最多 maxRefImages 张，第一张为主起始画面）
         context: Text（附加说明，拼到 prompt 尾部）
outputs: video: Json（任务快照 {taskId,status,progress,url,file,width,height,durationSec,aspect}）
         file: Text（artifact 文件名，如 video-vt-3f9a1c2b-1.mp4 = artifacts/<nodeId>-<taskId>-<attempt>.mp4）
```

`catalog.rs` 的 `default_config`（9 键）：

```json
{
  "botId": "",
  "model": "",
  "durationSec": 8,
  "aspect": "9:16",
  "prompt": "",
  "timeoutSec": 600,
  "pollMs": 3000,
  "busyRetries": 3,
  "maxRefImages": 3
}
```

校验（节点 config，`NodeFail::config` 非重试）：`durationSec ∈ {5,6,8,10}`；`aspect ∈ {"9:16","16:9"}`；`pollMs ∈ [1, 60000]`（默认 3000）；`timeoutSec ∈ [1, 1800]`（默认 600）；`busyRetries ≤ 5`；`maxRefImages ≤ 4`（默认 3）；`botId` 必须存在且启用。（`MIN_VIDEO_TIMEOUT_SEC` / `MIN_VIDEO_POLL_MS` / `MAX_REF_IMAGES_CEILING` 见 `video.rs`，UI 输入框同范围 clamp。）

### 2.2 节点 `video_compose`（本地 ffmpeg，辅）

```
inputs:  clips: Json（[{file|path, fit?}] 或上游 video 节点输出的数组）
         audio: Text（可选，artifact 名或本地路径）
outputs: file: Text（mp4 artifact 名）
         video: Json（{file,width,height,durationSec,fps,fit}）
```

`default_config`：`{ "aspect": "9:16", "height": 1920, "fps": 30, "fit": "contain", "ffmpegPath": "", "timeoutSec": 120 }`（`transitionSec` 已删：单条 `filter_complex` 里不做转场，段间直接 `concat`）。
`aspect=9:16, height=1920 → W=1080`；`aspect=16:9, height=1080 → W=1920`。
校验（节点 config，`NodeFail::config` 非重试）：`height ∈ [16, 4320]`（默认 1920）、`fps ∈ [1, 120]`（默认 30）、`fit ∈ {contain, cover}`、`timeoutSec ∈ [1, 3600]`（默认 120，`DEFAULT_COMPOSE_TIMEOUT_SEC` / UI 输入框同范围 clamp）。

**子进程墙钟上限（P8.44 rev64）**：`timeoutSec` 是 ffmpeg 子进程的墙钟上限（`run_child_with_timeout`：10 ms `try_wait` 轮询，到点 `kill()` + `wait()`；stderr 落 `%TEMP%/musedesk-child-*.log` 读后删）。原因：音频分支的 `-af apad` 无界、`-shortest` 是唯一收尾，换一份不认 `-shortest` 的 ffmpeg 构建或卡死就会无限写盘。到点删 `out_tmp` 并报 `ffmpeg timed out after {secs}s and was killed (raise config.timeoutSec, max 3600, for a longer compose)`（非重试）；`kill()` 失败不吞——子进程其实已退出就取其状态，否则报 `cannot kill ffmpeg …` 而不阻塞在 `wait()`。限制：Windows 无进程组 kill，`ffmpegPath` 指向 `.cmd`/wrapper 时孙进程不连带终止。

**不变形的唯一合法 filter（对照实验会断言字符串）**

```
contain（默认）: scale=W:H:force_original_aspect_ratio=decrease,pad=W:H:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1
cover          : scale=W:H:force_original_aspect_ratio=increase,crop=W:H,setsar=1
```

绝不出现裸 `scale=W:H`（直接拉伸）。ffmpeg 缺失 → `VideoError::Config("ffmpeg not found …")`，非重试。

### 2.3 任务记录 `projects/<id>/video/tasks.json`

```json
{
  "version": 1,
  "tasks": {
    "vt-3f9a1c2b": {
      "taskId": "vt-3f9a1c2b",
      "projectId": "p-…", "nodeId": "video", "attempt": 1,
      "accountId": "acc-…", "botId": "bot-…",
      "prompt": "…", "durationSec": 8, "aspect": "9:16", "model": "",
      "status": "processing",
      "progress": 42,
      "remoteId": "站点任务 id（站点有则记，无则空）",
      "url": "https://…mp4（临时签名，仅内存/记录用）",
      "file": "video-vt-3f9a1c2b-1.mp4",
      "width": 0, "height": 0, "durationMs": 0,
      "error": null, "warnings": [],
      "createdAt": 0, "updatedAt": 0, "completedAt": null
    }
  }
}
```

**状态机**

```
queued ──▶ submitting ──▶ processing ──▶ downloading ──▶ completed
   │            │              │              │
   └────────────┴──────────────┴──────────────┴──▶ failed / cancelled / interrupted
```

- 每次状态变化都 `atomic_write`（`store.rs:227`），中间态也写，为重启恢复留痕。
- **重启恢复**（对应 muse2api「重启后未完成任务标 interrupted」）：打开项目 / 启动后第一次读任务表时，凡 `status ∈ {queued,submitting,processing,downloading}` → `interrupted`，`error = "app restarted mid-task"`。节点重跑（attempt+1）生成新 `taskId`，不复用 interrupted。
- 终态只认 `completed / failed / cancelled / interrupted`。

### 2.4 二进制 artifact（`store.rs` 新增）

- `write_artifact_bytes(project_id, task_id, tag, attempt, ext, bytes) -> io::Result<PathBuf>`：文件名 `{safe(task_id)}-{safe(tag)}-{attempt}.{ext}`；`ext` 白名单 `mp4/mov/webm/png/jpg/m4a`，其它 → `bin`；沿用 `safe_component`（`store.rs:195`）与 `atomic_write`（`store.rs:227`）。
- `read_artifact_bytes(project_id, name) -> io::Result<Vec<u8>>`
- `artifact_path(project_id, name) -> Option<PathBuf>`（bare name，禁 `/ \ .. :`）
- `project_artifacts`（`bot_cmds.rs:200`）本来就列 `artifacts/` 全部文件，mp4 自动出现，不改。
- `project_artifact_text`（`bot_cmds.rs:234`）只读 UTF-8，二进制会报错 → 新增命令 `project_artifact_media(projectId, name) -> { name, mime, bytes, base64 | assetPath }`（≤ 8 MB 走 base64 IPC；> 8 MB 回 `assetPath`，见 §4.7 / §14）。

---

## 3. 运行时：`VideoDriver` 抽象（`musedesk-runtime/src/video.rs`）

```rust
pub enum VideoStatus { Queued, Submitting, Processing, Downloading, Completed, Failed, Cancelled, Interrupted }

pub struct VideoSubmit {
    pub prompt: String,
    pub first_frame: Option<String>,     // 路径 / data URL / artifact 名
    pub ref_images: Vec<String>,
    pub duration_sec: u32,
    pub aspect: String,                  // "9:16" | "16:9"
    pub model: String,
    pub account_id: String,
    pub project_id: String,
    pub node_id: String,
}

pub enum VideoError {
    Busy(String), Timeout(String), SiteChanged(String), Auth(String), Cancelled, Io(String), Config(String),
}
impl VideoError {
    pub fn retryable(&self) -> bool { matches!(self, VideoError::Busy(_) | VideoError::Timeout(_) | VideoError::Io(_)) }
}

pub trait VideoDriver {
    fn submit(&self, req: &VideoSubmit) -> Result<VideoTask, VideoError>;
    fn poll(&self, task_id: &str) -> Result<VideoTask, VideoError>;
    fn cancel(&self, task_id: &str) -> Result<(), VideoError>;
    fn download(&self, task_id: &str) -> Result<Vec<u8>, VideoError>;
}
```

- **driver 只做原子动作**；超时、重试、状态机、落盘都在运行时 `run_video`（与 muse2api 的 service 层重试一致）。
- `MockVideoDriver`（runtime 内）：脚本化 poll 序列 `Vec<Result<VideoTask, VideoError>>`，`submit` 造新 `taskId`，`download` 返回假 mp4（`ftyp` 头 + 固定字节）。全部状态机分支离线可测。
- `WebviewVideoDriver`（desktop）：持有 `AppHandle` + `account_id`。
  - `submit`：切窗口（`activate_window`）→ `wait_for_composer` → 选视频模式 → 填 prompt / 首帧 / 参考图 → 点生成 → 读 `remoteId`。
  - `poll`：`eval_value(VIDEO_TASK_STATE_SCRIPT)` 读进度条 / 状态 / 结果 URL。
  - `download`：`eval_value(VIDEO_FETCH_B64_SCRIPT)` —— 在页面内 `fetch(url)` → base64 回传（绕开 Rust 侧没有 HTTP 客户端）。
  - `cancel`：点站点停止按钮（探测不到则只丢本地任务，不报错）。
- `HttpVideoDriver`：预留，feature `video-http`，需要 reqwest（离线不启用，`Cargo.toml` 不写）。
- 站点脚本集中在 `apps/desktop/src/video_site.rs`：常量 + 选择器数组 + `SITE_SCRIPT_VERSION`。真站改版时探测脚本返回 `SiteChanged` 而不是 panic。

### 执行器接入（`executor.rs`）

`NodeRunner` 加一个带默认实现的方法，让状态机留在 runtime（可离线测），driver 动作留给壳：

```rust
pub enum VideoAction {
    Submit(VideoSubmit),
    Poll { task_id: String },
    Download { task_id: String },
    Cancel { task_id: String },
}
pub trait NodeRunner {
    fn run(&self, req: &NodeRequest) -> Result<NodeOutput, String>;
    fn video(&self, _req: &NodeRequest, _action: &VideoAction) -> Result<VideoTask, VideoError> {
        Err(VideoError::Config("video driver not wired".into()))
    }
}
```

`run_video`（executor 新增，对应 `run_group_chat` 的位置）流程：

1. 从 `inputs`/`config` 组 `VideoSubmit`（`prompt` 输入优先，空则 `config.prompt`；空 → `NodeFail::config`）。
2. `Submit` → 记 `submitting` → 写任务表 → 事件 `node.video_task`。
3. 循环 `Poll`：每 `pollMs` 一次；每次前 `poll_cancel`（`self.state.cancelled` 或 `store.cancel_requested`）→ 取消路径；`progress` 变化写任务表 + 事件。
4. `Busy` → 退避（2s / 4s / 8s）重试至多 `busyRetries`；`SiteChanged/Auth/Config` 立即 `NodeFail::config`。
5. `completed` → `Download`（失败重试 2 次）→ `write_artifact_bytes(..., "mp4", bytes)` → 记 `completed`，`width/height/durationMs` 从站点元数据或 mp4 `tkhd` 宽高读取。
6. 总预算 `timeoutSec` 从 submit 起算，超时 → `Cancel` 远端 → `failed(timeout)`（retryable）。
7. 返回 `NodeOutput { value: { video: {…}, file: "…mp4" }, raw: None }`。
8. `cacheable`：`VideoGenerate` 仅当 `value["video"]["status"] == "completed"` 才缓存（失败/中断不缓存，重跑能重新提交）；`VideoCompose` 同规则。

`run_node` 分派新增：`NodeKind::VideoGenerate => self.run_video(node_id, inputs, attempt, runner)`，`NodeKind::VideoCompose => self.run_compose(node_id, inputs, attempt)`（compose 纯本地，探测 ffmpeg + `Command::new`）。

`domain.rs`：`NodeKind` 加 `VideoGenerate` / `VideoCompose`（`as_str` = `video_generate` / `video_compose`），`ALL` 17 项；`node_ports` 按 §2.1 / §2.2。

---

## 4. 画布拖拽连线（`ui/app.js`）

### 4.1 现状（要改的点）

- 连线是**点选式**：`onPortClick`（`app.js:820`）先点出端口再点入端口 → `connectPorts`（`:846`）校验未知端口 / `typesCompatible` / 重复边 → `g.edges.push`（`:866`）。
- 边画在 `#wb-edges`（`index.html:174`）里，`drawEdges`（`:891`）用 `anchorOf`（`:868`）取 `.port` 元素的 `getBoundingClientRect` 作为锚点。
- 卡片拖动 `makeDraggable`（`:1432`）在 `pointerdown` 时 `if (ev.target.closest("button")) return;`（`:1434`）—— 端口就是 `<button class="port">`，所以端口上按下天然不会拖卡片。
- Esc 只处理 `wb.linkFrom`（`:1912`）。

### 4.2 新增状态

```js
wb.drag = null; // { from:{node,port,dir,ty}, x, y, pointerId, moved, hover:{node,port,dir}|null, verdict:"ok"|"bad"|null, reason:"" }
```

### 4.3 事件流

| 事件 | 行为 |
| --- | --- |
| `.port` `pointerdown` | `stopPropagation` + `preventDefault`；记录 `from`（含 `dir`）与起点锚点（`anchorOf`）；`setPointerCapture`；`wb.drag = {…, moved:false}`；`body.classList.add("linking")` |
| `pointermove`（captured） | 位移 > 6 px 才 `moved = true`；把指针换算到画布坐标 `x = ev.clientX - cr.left + canvas.scrollLeft`、`y = ev.clientY - cr.top + canvas.scrollTop`；`document.elementFromPoint(ev.clientX, ev.clientY)?.closest(".port")` 命中检测；判定 `verdict`（见 4.4）；重画 ghost；给命中端口加 `target-ok` / `target-bad` |
| `pointerup` | `moved && hover && verdict==="ok"` → `connectPorts(from, to)`；`moved && hover && verdict==="bad"` → `wb.editError = reason` + `renderProject()`；`moved && !hover` → 静默取消；`!moved` → 走原 `onPortClick` 语义（点选回退） |
| `pointercancel` / Esc | 取消拖拽：清 ghost、清高亮、`wb.drag = null` |
| 边缘自动滚动（可选） | 指针在 `#wb-canvas` 边缘 40 px 内时 `scrollLeft/scrollTop ± 12`，ghost 跟着重算 |

### 4.4 判定规则（复用 `connectPorts` 同一套文案）

1. 同方向端口 → 不算候选（ghost 跟随指针，无高亮）。
2. 自己连自己（`from.node === cand.node`）→ `bad`，`reason = "不能连自己"`。
3. `portType(kind, port, dir)` 任一为空 → `bad`，`reason = "未知端口：…"`。
4. `!typesCompatible(ft, tt)` → `bad`，`reason = "端口类型不匹配：from.port(ft) → to.port(tt)"`。
5. 已存在同一条边 → `bad`，`reason = "这条连线已经存在"`。
6. 其它 → `ok`。
7. **反向拖拽**：从 `in` 端口起拖时 `from.dir === "in"`，命中的 `out` 端口作为 `from` 交给 `connectPorts`（`connectPorts` 参数顺序恒为 out→in）。

### 4.5 ghost 渲染（单独图层，不重画整张边图）

- `index.html` 在 `#wb-edges` 之后加 `<svg id="wb-ghost" class="ghost-layer" pointer-events="none"><path class="ghost-line"/></svg>`。
- 路径与 `drawEdges` 同一套贝塞尔：`M ax ay C ax+dx ay, bx-dx by, bx by`，`dx = max(36, |bx-ax|/2)`。
- 悬停 `ok` 时终点吸附到目标端口锚点；否则终点 = 指针坐标。
- CSS：`.ghost-line{fill:none;stroke:var(--accent);stroke-width:2;stroke-dasharray:6 4}`，`bad` 时 `stroke:var(--flag)`。

### 4.6 几何不变形保证（「不变形」的第一层含义）

- 锚点取 `.port` 元素中心（`anchorOf` 用 `getBoundingClientRect`），不是卡片中心 —— 边永远从端口圆点出发，不穿卡片、不偏斜。
- 拖线过程 `card` 的 `left/top` 不被改动（`makeDraggable` 已忽略 `button` 上的 `pointerdown`；`pointerdown` 里再 `stopPropagation` 双保险）。
- ghost 画在独立图层，不调用 `drawEdges`（不会触发整张边图的重新布局 / 闪烁）。
- 滚动/窗口尺寸变化后坐标换算都加 `canvas.scrollLeft/scrollTop`（与 `anchorOf` 一致）。
- 连线删除命中区：每条边额外叠一条透明宽路径（`stroke-width:14`，`pointer-events:stroke`）便于点中，`title` 文案不变。

### 4.7 UI 其余部分（视频）

- inspector：`video_generate` 表单（bot 选择、时长 5/6/8/10、画幅 9:16/16:9、prompt 兜底、超时、重试）；运行中进度条取 `node.video_task` 事件。
- 产物列表：mp4 条目加 `▶` 与时长；点击打开预览面板：`<video controls playsinline>`，容器 `aspect-ratio: width / height`（9:16 → `9 / 16`，16:9 → `16 / 9`），`object-fit: contain` —— **不拉伸**（「不变形」的第二层含义）。
- 媒体加载：≤ 8 MB 走 `project_artifact_media`（base64 → Blob URL）；> 8 MB 同一命令回 `assetPath`（不带 base64），前端 `convertFileSrc(assetPath)` 走 Tauri asset protocol（`tauri.conf.json` 的 `app.security.assetProtocol: { enable: true, scope: ["$APPDATA/workspace/projects/*/artifacts/*"] }` + `Cargo.toml` 的 `tauri` feature `protocol-asset`；不需要 `capabilities` 的 `asset:default`，tauri 2.13.1 没有该权限目录 —— 实际落地偏差见 §14）；`project_artifact_bytes(offset,length)` 分段拼 Blob 的兜底仍未实现。

---

## 5. 事件

`node.video_task` payload：`{ nodeId, taskId, status, progress, file?, error? }`。
写入路径：`run_video` 每次状态变化 → `record_event_bot("node.video_task", …)` → `projects/<id>/events.jsonl` → 现有事件流 UI 自动显示（`app.js:1411` 的 `wb.events` 列表）；同时 `atomic_write` 任务表。

---

## 6. 失败与恢复矩阵

| 场景 | 处理 | 重试 |
| --- | --- | --- |
| 站点 busy / 503 | 退避 2s / 4s / 8s，最多 `busyRetries` 次 | 是（`Busy`） |
| 轮询超时（`timeoutSec`） | `Cancel` 远端 → `failed(timeout)` | 是（`Timeout`） |
| 站点改版（探测不到生成按钮 / 任务卡） | `SiteChanged`，错误带 `SITE_SCRIPT_VERSION` | 否 |
| 账号未登录 / 掉登录 | `Auth` | 否 |
| 下载失败 | 下载重试 2 次 | 是（`Io`） |
| 进程重启 | `recover_interrupted()` 把中间态标 `interrupted` | 节点重跑新 taskId |
| 用户取消 | `poll_cancel` → `driver.cancel` → `cancelled` | — |
| ffmpeg 缺失（`video_compose`） | `Config("ffmpeg not found …")` | 否 |
| 时长 / 画幅越界 | `Config`（`NodeFail::config`） | 否 |

---

## 7. 测试计划

**Rust（runtime，离线，`tests/p8_video.rs`）**

1. 状态机主路径：`MockVideoDriver` 脚本 `[progress 10, 40, 80, completed]` → `download` → 任务表 `completed`、`file` 落盘（字节相等）。
2. busy 重试：`[Busy, Busy, Busy, completed]` 成功；`[Busy×4]` → failed 且错误含 busy。
3. 超时：`timeoutSec` 极小 + poll 永不完成 → failed(timeout) 且发出 Cancel 动作。
4. 取消：`store.cancel_requested` 置位 → 任务 `cancelled`，不再 poll。
5. 重启恢复：写中间态 `tasks.json` → 新建 `VideoTaskStore` → 状态变 `interrupted`。
6. 下载失败重试：`download` 先 `Io` 两次再成功。
7. 缓存：`completed` 命中缓存（第二次不调 driver）；`failed` 不缓存（重跑会重新 submit）。
8. 配置校验：`durationSec=7` / `aspect="1:1"` → 非重试 config 失败，不调 driver。
9. `video_compose` filter：`contain` / `cover` 字符串含 `force_original_aspect_ratio`，且不含裸 `scale=W:H`（断言）。
10. `domain`：`ALL.len() == 17`、`video_generate` / `video_compose` 端口表与 `as_str`。

**UI smoke（`rust/scripts/ui_smoke.mjs`，headless Chrome + fake `window.__TAURI__`）**

- 拖拽成边：`pointerdown(out)` → `pointermove(到目标 in 上方)` → 断言 `#wb-ghost` 有路径、目标 `.port` 带 `target-ok` → `pointerup` → `edges +1` 且 `#wb-edges path` 数 +1。
- 类型不匹配：拖到不兼容 in → `target-bad` → `pointerup` 后 `#wb-edit-error` 含「端口类型不匹配」，`edges` 不变。
- 反向拖拽：`pointerdown(in)` → `pointermove(out)` → `pointerup` → 成边方向为 out→in。
- 拖到空白取消：ghost 消失、`edges` 不变。
- 点击（位移 < 6 px）仍走点选流程。
- Esc 取消拖拽。
- **不变形断言**：整个拖线过程中卡片 `style.left/top` 不变。
- 视频预览：fake `project_artifact_media` → 渲染 `<video>` 且 `style.objectFit === "contain"`、容器 `aspectRatio` 为 `9 / 16`。

**对照实验（写进 `VERIFICATION.md` 的 `## 对照实验`）**

- F1 去掉 `pointerup` 的 `connectPorts` 调用 → smoke 拖拽成边用例失败。
- F2 去掉 `typesCompatible` 判定（一律 `ok`）→ 类型不匹配用例失败。
- F3 去掉 `force_original_aspect_ratio`（改回裸 `scale`）→ filter 断言失败。
- F4 去掉 `recover_interrupted()` → 重启恢复用例失败。

---

## 8. 分期

| 期 | 内容 | 依赖 | 可立即验证 |
| --- | --- | --- | --- |
| **M1** | 画布拖拽连线（ghost、命中、类型校验、反向、Esc、点选回退、宽命中区）+ smoke 断言 | 无（纯前端） | 是（headless smoke） |
| **M2** | `video_generate` 节点 + `VideoDriver` / `MockVideoDriver` + 状态机 + `tasks.json` + `Store` 二进制 artifact + 事件 + `<video>` 预览 | M1 无关，可并行 | 是（runtime 测试 + smoke） |
| **M3** | `video_compose` 节点（ffmpeg 探测、contain/cover、音频） | 无 | 是（filter 断言；真实 ffmpeg 需本机安装） |
| **M4** | 真站验收（webview 驱动提交 / 轮询 / 下载 + 站点选择器校对） | 会话 1 恢复、muse.ai 可访问 | 真壳后 |

---

## 9. 待你定的两件事

1. **「不变形」的所指**：本设计按「两者都保」写 —— (a) 画布连线/节点几何不变形（端口锚点、拖线不动卡片）；(b) 视频画幅 9:16 / 16:9 不拉伸（`object-fit: contain` + ffmpeg `force_original_aspect_ratio`）。若你指的是画面内容（如人物比例）或别的，请指出。
2. **视频从哪来、先做哪期**：`video_generate` 走站点异步任务（muse2api 同款：提交 → 轮询 → 下载 mp4 落 artifacts），`video_compose` 走本地 ffmpeg 合成；还是两者都做。M1 拖拽连线无论如何都先做（它不依赖视频来源）。

## 10. v0.1 → 实现偏差（P8.36 落地后回填）

- 校验范围以代码为准：`timeoutSec` 1..=1800、`pollMs` 1..=60000、`busyRetries` 0..=5、`maxRefImages` ≤ 4（默认 3）；UI 的 `clampCfgNum` 同范围，空串删键让 executor 默认值生效。
- `video_compose` 没有 `transitionSec`：`filter_complex` 里逐段 fit 后直接 `concat=n=N:v=1:a=0`，单段用 `[v0]null[vout]`；音频只做 `-map {i}:a? -c:a aac -shortest`。
- 站点选择器落在 `apps/desktop/src/video_site.rs`（不是 `upstream/`），脚本一律同步 IIFE 返回普通对象（`eval_value` 走 `JSON.stringify`，Promise 会变 `{}`），`SITE_SCRIPT_VERSION = 1`（M4 之后是 2，见 §12；P8.38 后为 3，见 §13）；`task_from` 只在快照**没有 `status` 字段**时把 `{error:kind}` 当驱动错误。
- 产物名 `artifacts/<safe(nodeId)>-<safe(taskId)>-<attempt>.mp4`（`Store::write_artifact_bytes`）。
- 预览走 `project_artifact_media`：≤ 8 MB base64（`MAX_MEDIA_BYTES = 8 MiB`）+ Blob URL；> 8 MB 回 `assetPath` + `convertFileSrc` 走 asset protocol（P8.39 落地，见 §14；旧行为是超过 8 MB 只 `alert`）。`project_artifact_bytes` 兜底仍未实现。
- `compose_clips` 额外接受**裸字符串**（`InputText` / `file` 端口直接接进来的单个 clip 名）；以 `[` / `{` 开头且能 `serde_json::from_str` 的仍按 JSON 递归。

## 11. rev55 修订（rev54 的 7 条 NOTE）

- **自连**：`edgeVerdict` 加 `from.node === to.node → "不能连自己"`，点选路径与拖拽路径共用同一句文案（`dragVerdict` 不再重复判定）。
- **poll 终态**：轮询快照若已是 `cancelled` / `interrupted`，立即按 `VideoError::Config` 失败（不重试），不再空转到 `timeoutSec`；循环末尾的 sleep 改为 `!task.status.is_terminal()` 才睡。
- **submit busy 退避受 deadline 约束**：submit 循环顶部检查 `Instant::now() >= deadline`，busy 等待 `min(backoff, remaining)`；超时走与 poll 循环同一个 `video_timeout` 助手（Cancel 远端 + 行标 `timeout after Ns` + 事件 + retryable）。
- **`videoProgressOf`**：关键字分支先于百分比正则（`failed: … 30%` 不再被当成进度），正则收紧为 `^\S+ ([a-z_]+) (\d+)%$`（只认 `TASKID STATUS N%`），新增 `submit busy` → `busy` 与 `cancelled` → `cancelled` 分支（`cancelled` 在 `failed` 之后判，`failed: … task cancelled …` 仍读作 `failed`），删掉不可达的 `composed` 分支。
- **文档**：本节标题由重复的 `## 8.` 改为 `## 10.`；§1 表 `bot_cmds.rs` 行号 `1000` → `1034`；§2 的「9 键 + 3 扩展」改为「9 键」；`VERIFICATION.md` 末尾过期的 DESIGN 括注已改写。
- **smoke**：新增点选自连（`不能连自己`）、`mutePortClick`（拖拽后紧跟的 click 被吞、下一次 click 正常连线）、`busy`、`cancelled 40%`、`failed … 30%` 五条断言；恒真的「compose 无进度条」标题标注为 invariant，`composed` 事件那条改为「compose 卡片无进度条且不串到 video_generate 卡片」。

## 12. rev56 修订（M4 真站验收 → 站点脚本 v2：聊天流）

真站没有 `/video` 页面：`https://muse.ai/video` 是聊天壳，资源库视频页的「创建视频」只是跳到 `https://muse.ai/` 并把 composer 预填成 `I want to create a video of`。所以 §1 里「视频页 + 生成按钮 + 时长/画幅 chip + 进度条」的 v1 假设整段作废，脚本改成驱动一次聊天回合：

| 环节 | 选择器 / 行为（v2） |
| --- | --- |
| 页面 | `chat_url_of(base)` = `scheme://host/`；`ensure_video_page` 先 eval `HAS_PROMPT_SCRIPT`（`textarea[data-hatch-composer-prehydration-input]`；v2 时还回退任意 `textarea`，P8.38 后只认前者，见 §13），在就**不导航**（保住 `window.__musedeskVideoBase` 与在跑的任务），不在才跳聊天根并等 composer（`VIDEO_PAGE_TIMEOUT_MS = 20 s`） |
| submit | 文本 = `VIDEO_PROMPT_PREFIX`（`"I want to create a video of "`）+ prompt；只认 `textarea[data-hatch-composer-prehydration-input]`（不回退任意 `textarea`）；原生 `HTMLTextAreaElement` setter + `input` 事件；基线写 `window.__musedeskVideoBase`（已有气泡的 `aria-label` 数组）与 `window.__musedeskVideoLastBody`（最后一条 `[data-hatch-assistant-message-body]` 文本）；点 `[data-hatch-composer-action="send"] button`；`[data-hatch-composer-action="stop"]` 在 → `{error:"busy"}`；没有 send 按钮 → `{error:"siteChanged", "send button not found (script v2)"}` |
| poll | 气泡 = `[data-hatch-thread-media][data-hatch-video-wrapper="true"]`，`aria-label` 形如 `打开动画视频<file>.mp4`，文件名里有站点 uuid（正则取出来当 `remoteId`）。有 `remoteId` 按 id 找；没有则按基线找第一个不在基线里的气泡。基线丢了（页面刷新）→ 重置基线、返回 `processing 10`。找到气泡后点它开 `[data-hatch-media-lightbox]`（`role=dialog`，`h2` = 文件名），报 `processing 60`；下一轮按灯箱标题是否含本任务 id 判归属（`mine`）：不属于本任务（上次遗留 / 用户点了别的视频）→ 点关闭（否则 `Escape`）再报 `processing 55`；自己的灯箱无 `<video>` → `65`；有 `<video>` 但 `videoWidth/videoHeight` 有 0 → `80`；两轴都 >0 才 `completed`（带 `blob:` src + `width/height`）。无气泡时：`stop` 在 → `processing 20`；否则看最后一条助手消息是否变了（且 submit 记过基线 `seen` 非空）并匹配 `can't/cannot/unable to/failed to … create\|generate\|make` 或 `无法生成/不能生成/生成失败` → `failed`，否则 `processing 40` |
| cancel | 先关残留灯箱（`button[aria-label="关闭"]`，否则 `Escape`），再点 `[data-hatch-composer-action="stop"] button` 或 `[data-testid="hatch-composer-stop-button"]`；`remoteId` 可为 `null` |
| download | 不变（页面内 `fetch`，`blob:` 也走这条）；读完字节后调 `CLOSE_LIGHTBOX_SCRIPT` 关灯箱（`button[aria-label="关闭"]`，否则 `Escape`） |
| `task_from` | 追加 `width` / `height`（灯箱播放器报的像素尺寸） |

真站实测（muse-A，2026-12-21）：一次任务 116 s 走完 submit → processing → completed，`remoteId 0287bfa1-…`、1280×720、产物 12,793,914 B（`ftyp isom`/`moov`/`mdat` 完整）。

偏差 / 限制：
- 聊天流**不能**选时长与画幅：真站自己决定（观测 10 s、1280×720），任务行里的 `durationSec` / `aspect` 只是请求值。
- 气泡只有 poster `<img>`，真 `<video>` 要开灯箱才挂载 —— 所以 poll 会点开灯箱，下载完再关掉。
- 认新气泡靠 `window.__musedeskVideoBase`；整页刷新会丢基线，脚本宁可等 `timeoutSec` 也不把旧视频当这次的结果。
- `data-hatch-*` / `aria-label` 是 muse.ai 内部命名，改版即失效，`SITE_SCRIPT_VERSION` 当时为 2（P8.38 后为 3，见 §13）。
- rev56 审议后加的守卫：`mine`（灯箱归属，非本任务先关再等）、`videoWidth > 0 && videoHeight > 0` 才 `completed`（真站探针曾拿到 0×0）、失败文案要 `seen &&`（页面刷新丢基线后不误判旧文案）、submit 不回退任意 `textarea`、cancel 先关残留灯箱；单测 `rev56_guards_stale_lightbox_zero_size_and_old_failure_line` 钉住这五条（desktop 25 passed，`video_site::tests` 8 条）。
- 未修 NOTE（4 条）：`video_timeout` / 失败路径不关灯箱（靠下一次 poll 的 `mine=false` 或 cancel 关）；`video_download` 的 `CLOSE_LIGHTBOX_SCRIPT` 走 `video_eval`（会先过 `ensure_video_page`，灯箱开时 `textarea` 仍在 DOM，不导航）；`HAS_PROMPT_SCRIPT` 仍回退任意 `textarea`；`cancel_script` 找不到 stop 也回 `cancelled`（无害）。以上 4 条与 rev55 遗留的两条（poll sleep 未按 remaining 钳制、submit 阶段 `remote_id` 为空仍发 Cancel）已在 §13 / P8.38 闭合。

## 13. rev58 修订（P8.38：闭合 rev55 / rev56 的 6 条 NOTE）

- **poll sleep 受 deadline 钳制**：poll 循环的 busy 分支与循环尾都是 `sleep(poll_ms.min(remaining))`（`executor.rs:2275` / `:2282`）；`pollMs` 上限 60 s 时不再超期一个轮询间隔才超时。
- **取消只看任务是否已启动**：`video_started`（`executor.rs:2415`）= `remote_id.is_some()` 或已过 `Submitting` / `Queued` —— v2 聊天流的 submit 不回 remoteId，生成阶段 `remote_id` 为 `None`，但仍要能取消；`cancel_remote_if_started`（`:2422`）只在 `video_started` 时发 `VideoAction::Cancel`，submit 循环 / poll 循环的取消路径 / `video_timeout` 共用（submit 阶段不发，生成中无 remoteId 仍发）。
- **超时与失败路径关灯箱**：`VideoAction::CloseLightbox { account_id }`（`video.rs:250`，label `close_lightbox`）；`video_timeout`（`executor.rs:2448`）与 `fail_video`（`executor.rs:2384`，多一个 `runner` 参数）都经 `dismiss_video_lightbox`（`:2436`，也以 `video_started` 门控 —— submit 阶段失败没开过灯箱就不发）各发一次；desktop 侧走 `video_eval_raw` + `CLOSE_LIGHTBOX_SCRIPT`（`bot_cmds.rs:1101`）。
- **关灯箱不 ensure 页面**：`video_eval` 拆为 `video_eval_with(..., ensure_page: bool)`（`bot_cmds.rs:1148`），`video_eval_raw`（`:1139`）不跑 `ensure_video_page`；`video_download` 收尾（`:1204`）与 `CloseLightbox` 动作走它（不会在读 bytes 后重载聊天页、清掉线程与基线）。
- **`HAS_PROMPT_SCRIPT` 只认 composer**：`textarea[data-hatch-composer-prehydration-input]`（`video_site.rs:54`），不回退任意 `textarea`。
- **`cancel_script` 无 stop 回 `not_running`**（`video_site.rs:192`）；desktop 的 Cancel 分支见 `not_running` 回 `VideoError::Config("cancel: no stop button on the page (nothing is generating)")`（`bot_cmds.rs:1094`），不冒充已取消。
- `SITE_SCRIPT_VERSION` 2 → 3（`video_site.rs:37`）。测试：desktop 25 → 26（`video_site::tests` 9）、`p8_video` 15 → 18（新 `video_generate_poll_sleep_never_overshoots_the_deadline`、`video_generate_cancel_still_sent_while_generating_without_remote_id`、`video_generate_failure_closes_the_lightbox`）；对照 G1–G7（`verify-shell/p836_cf_rev58.py`，1 / 1 / 1 / 1 / 1 / 2 / 3 红）。

## 14. rev59 修订（P8.39：> 8 MB 预览走 Tauri asset protocol）

- **回包分两种形状**：`media_reply(name, path, len)`（`bot_cmds.rs:275`）：`len <= MAX_MEDIA_BYTES`（`:269`，8 MiB）照旧 `{name, mime, bytes, base64}`；`len > MAX_MEDIA_BYTES` 只回 `{name, mime, bytes, assetPath}`，不读文件、不走 IPC。
- **asset 协议怎么开**：`rust/apps/desktop/Cargo.toml` 的 `tauri` 加 feature `protocol-asset`（tauri 2.13.1 该 feature 拉 `http-range 0.1.6`，`Cargo.lock` 新增一条）；`tauri.conf.json` 的 `app.security.assetProtocol = { enable: true, scope: ["$APPDATA/workspace/projects/*/artifacts/*"] }`。`$APPDATA` 在 tauri 2.13.1 就是 `app_data_dir()`，workspace root 是 `app_data_dir/workspace`（`bot_cmds.rs:39`），所以 scope 的路径是 `$APPDATA/workspace/projects/*/artifacts/*` —— §4.7 原稿的 `$APPDATA/com.musedesk.rust/projects/*/artifacts/*` 少了一层 `workspace` 且多写了一层应用目录名，会匹配不到真路径；`capabilities` 也不需要 `asset:default`（tauri 2.13.1 没有 `asset` 权限目录，核心协议不查 capability）。
- **tauri-build 自己会拦配置**：`assetProtocol.enable` 与 `protocol-asset` feature 不一致时编译期报错（`enable: false` + feature 在 → "remove the `protocol-asset` feature"；feature 去掉 + `enable: true` → "add the `protocol-asset` feature"），所以两半不可能只改一半上线；`asset_protocol_config_covers_media_previews` 再把 scope 文案钉死。
- **前端**：`const convertFileSrc = window.__TAURI__.core.convertFileSrc;`（`app.js` 顶部，`withGlobalTauri`）；`openVideoArtifact`（`:1828`）见 `media.assetPath` 就回收旧 blob（如有）并 `src = convertFileSrc(media.assetPath)`，不建 Blob URL（`wb.previewUrl` 保持 `null`）。
- **范围**：scope 只放行 `projects/*/artifacts/*`；真壳里对 `C:\Windows\win.ini` 的 asset 请求回 403（`verify-shell/p839_shell.out`）。
- 测试：desktop 26 → 28（`media_preview_switches_to_an_asset_path_above_eight_megabytes`、`asset_protocol_config_covers_media_previews`）；ui_smoke 331 → 336；对照 G1–G7（`verify-shell/p839_cf.py`；G1–G3 单测红、G5 / G6 smoke 红、G4 / G7 在 tauri-build 构建期就红）。

## 15. rev60 修订（P8.40：download 重试 sleep 按 deadline 钳制）

- **download 的 Io 重试 sleep 不再裸睡 `poll_ms`**：`run_video` 的 download 重试分支改成 `let remaining = deadline.saturating_duration_since(Instant::now()); sleep(Duration::from_millis(cfg.poll_ms).min(remaining));`（`executor.rs:2308-2312`），与已有的 submit busy（P8.36 rev55）/ rev58 的 poll sleep 用同一个 deadline（`timeoutSec` 从 submit 起算）。
- **为什么**：`pollMs` 上限 60 s（`MAX_VIDEO_POLL_MS`），旧代码在 download 失败两次时会先睡满 `2 × poll_ms`（最多 120 s）才重试，超期一个数量级；钳制后剩余预算为 0 就立即重试（最多 2 次），不把整个节点挂住。
- 测试：`p8_video` 18 → 19（`video_generate_download_retry_sleep_is_clamped_by_the_deadline`：`timeoutSec 1` + `pollMs 5000` + 两次 `Io` 失败 → 第三次成功，`elapsed < 3 s`，download 调 3 次、`warnings` 里 2 条 `download failed`）；对照 G1（回退成裸 `sleep(poll_ms)`）红 10.05 s、G2（改成固定 4 s 上限而非 deadline）红 8.05 s（`verify-shell/rev60_cf.py` / `rev60_cf_G1.out` / `rev60_cf_G2.out`）。
