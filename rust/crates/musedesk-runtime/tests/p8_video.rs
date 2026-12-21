//! P8.36: the video nodes — `video_generate` (site async task, muse2api-style) and
//! `video_compose` (local ffmpeg).
//!
//! Contract pinned here:
//! - `video_generate` drives submit -> poll (every `pollMs`) -> download -> binary artifact,
//!   persisting `video/tasks.json` after every state change; the output carries the task
//!   snapshot on `video` and the artifact name on `file`;
//! - submit `Busy` backs off and retries at most `busyRetries` times; `SiteChanged` / `Auth` /
//!   config errors are not retried; a timed-out task cancels the remote and fails retryable;
//! - a cancel flag (or `state.cancelled`) cancels the remote and marks the row `cancelled`;
//! - a non-terminal row left by a previous process becomes `interrupted` on the next run;
//! - a download `Io` error is retried twice; the mp4's real frame size is read from `tkhd`;
//! - only a `completed` video is cached — failed / cancelled rows are resubmitted on a rerun;
//! - `video_compose` validates clips, builds a `contain` / `cover` filter graph that never
//!   stretches, and reports a missing ffmpeg as a deterministic config error.

use musedesk_core::domain::{Bot, BotRole, Edge, Graph, Node, NodeKind, PortRef, Project};
use musedesk_core::graph::NodeState;
use musedesk_core::store::Store;
use musedesk_runtime::bots::*;
use musedesk_runtime::executor::*;
use musedesk_runtime::projects::*;
use musedesk_runtime::video::*;
use serde_json::json;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::PathBuf;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("musedesk-p8v-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn bot_draft(name: &str) -> BotDraft {
    BotDraft {
        account_id: "acc-1".into(),
        name: name.into(),
        role: Some(BotRole::Worker),
        role_card: format!("你是{name}"),
        output_format: "Markdown".into(),
        private_memory: String::new(),
    }
}

fn project_draft(member: &str) -> ProjectDraft {
    ProjectDraft {
        name: "P8.36 视频".into(),
        brief: "出一段视频".into(),
        goal: String::new(),
        member_bot_ids: vec![member.to_string()],
        graph: None,
        max_dispatches: None,
        require_human_approval: false,
    }
}

fn node(id: &str, kind: NodeKind, config: serde_json::Value) -> Node {
    Node {
        id: id.into(),
        kind,
        title: id.into(),
        config,
    }
}

fn edge(from: (&str, &str), to: (&str, &str)) -> Edge {
    Edge {
        from: PortRef {
            node: from.0.into(),
            port: from.1.into(),
        },
        to: PortRef {
            node: to.0.into(),
            port: to.1.into(),
        },
    }
}

fn set_graph(store: &Store, project_id: &str, graph: Graph) {
    update_project(
        store,
        project_id,
        ProjectPatch {
            graph: Some(graph),
            ..Default::default()
        },
        1_500,
    )
    .unwrap();
}

fn exec_for(store: &Store, project_id: &str) -> Executor {
    Executor::new(
        store.clone(),
        load_project(store, project_id).unwrap(),
        list_bots(store).unwrap(),
    )
}

fn setup(tag: &str) -> (Store, Project, Bot) {
    let dir = temp_dir(tag);
    let store = Store::new(&dir);
    let bot = create_bot(&store, bot_draft("画师"), 1_000).unwrap();
    let placeholder = create_bot(&store, bot_draft("占位成员"), 900).unwrap();
    let project = create_project(&store, project_draft(&placeholder.id), 2_000).unwrap();
    (store, project, bot)
}

fn events_of(store: &Store, project_id: &str, kind: &str) -> Vec<String> {
    store
        .read_events(project_id)
        .unwrap()
        .iter()
        .filter(|e| e.kind == kind)
        .map(|e| e.text.clone().unwrap_or_default())
        .collect()
}

fn tasks(store: &Store, project_id: &str) -> Vec<VideoTask> {
    VideoTaskStore::new(store.clone(), project_id)
        .load()
        .into_values()
        .collect()
}

/// A tiny but structurally valid mp4 header: `ftyp` + `moov/trak/tkhd(w x h)`.
fn fake_mp4(w: u32, h: u32) -> Vec<u8> {
    let mut tkhd_payload = vec![0u8; 84];
    let n = tkhd_payload.len();
    tkhd_payload[n - 8..n - 4].copy_from_slice(&(w << 16).to_be_bytes());
    tkhd_payload[n - 4..].copy_from_slice(&(h << 16).to_be_bytes());
    let mut tkhd = Vec::new();
    tkhd.extend_from_slice(&((8 + tkhd_payload.len()) as u32).to_be_bytes());
    tkhd.extend_from_slice(b"tkhd");
    tkhd.extend_from_slice(&tkhd_payload);
    let mut trak = Vec::new();
    trak.extend_from_slice(&((8 + tkhd.len()) as u32).to_be_bytes());
    trak.extend_from_slice(b"trak");
    trak.extend_from_slice(&tkhd);
    let mut moov = Vec::new();
    moov.extend_from_slice(&((8 + trak.len()) as u32).to_be_bytes());
    moov.extend_from_slice(b"moov");
    moov.extend_from_slice(&trak);
    let mut file = Vec::new();
    file.extend_from_slice(&20u32.to_be_bytes());
    file.extend_from_slice(b"ftypisom");
    file.extend_from_slice(&[0u8; 8]);
    file.extend_from_slice(&moov);
    file
}

/// Scripted `NodeRunner::video`: wraps `MockVideoDriver`, logs every action, and lets a test
/// fail the next N submit / poll / download actions with a chosen error.
struct VideoRunner {
    driver: MockVideoDriver,
    actions: RefCell<Vec<String>>,
    submit_fail: RefCell<VecDeque<VideoError>>,
    poll_fail: RefCell<VecDeque<VideoError>>,
    download_fail: RefCell<VecDeque<VideoError>>,
    /// `(action label, store, project_id)`: when the driver is asked to do that action it also
    /// raises the project cancel flag, the way a user pressing Stop mid-task would.
    cancel_on: RefCell<Option<(String, Store, String)>>,
    /// rev58: the v2 chat flow's submit reply carries no remote id (the uuid comes only with
    /// the final video bubble) — clear it on the driver snapshot to simulate that.
    submit_no_remote: RefCell<bool>,
}

impl VideoRunner {
    fn new() -> Self {
        Self {
            driver: MockVideoDriver::new(),
            actions: RefCell::new(Vec::new()),
            submit_fail: RefCell::new(VecDeque::new()),
            poll_fail: RefCell::new(VecDeque::new()),
            download_fail: RefCell::new(VecDeque::new()),
            cancel_on: RefCell::new(None),
            submit_no_remote: RefCell::new(false),
        }
    }

    fn submit_without_remote_id(&self) -> &Self {
        *self.submit_no_remote.borrow_mut() = true;
        self
    }

    /// Raises the cancel flag as soon as the driver performs `label` (`submit` / `poll` / ...).
    fn cancel_on(&self, label: &str, store: &Store, project_id: &str) -> &Self {
        *self.cancel_on.borrow_mut() = Some((label.to_string(), store.clone(), project_id.to_string()));
        self
    }

    fn snap(&self, status: VideoStatus, progress: u8, url: Option<&str>) -> &Self {
        let mut t = MockVideoDriver::snapshot("remote-1", status, progress);
        t.url = url.map(str::to_string);
        self.driver.push_poll(Ok(t));
        self
    }

    fn download_ok(&self, bytes: Vec<u8>) -> &Self {
        self.driver.push_download(Ok(bytes));
        self
    }

    fn submit_busy(&self, n: usize) -> &Self {
        for _ in 0..n {
            self.submit_fail
                .borrow_mut()
                .push_back(VideoError::Busy("site overloaded (503)".into()));
        }
        self
    }

    fn count(&self, label: &str) -> usize {
        self.actions.borrow().iter().filter(|a| *a == label).count()
    }

    fn actions(&self) -> Vec<String> {
        self.actions.borrow().clone()
    }
}

impl NodeRunner for VideoRunner {
    fn run(&self, _req: &NodeRequest) -> Result<NodeOutput, String> {
        Err("video runner: `run` is not used".into())
    }

    fn video(&self, action: &VideoAction) -> Result<VideoReply, VideoError> {
        let label = action.label().to_string();
        self.actions.borrow_mut().push(label.clone());
        if let Some((want, store, project_id)) = self.cancel_on.borrow().clone() {
            if want == label {
                let _ = store.request_cancel(&project_id);
            }
        }
        match action {
            VideoAction::Submit(s) => {
                if let Some(e) = self.submit_fail.borrow_mut().pop_front() {
                    return Err(e);
                }
                let mut t = self.driver.submit(s)?;
                if *self.submit_no_remote.borrow() {
                    t.remote_id = None;
                }
                Ok(VideoReply::Task(t))
            }
            VideoAction::Poll {
                task_id, remote_id, ..
            } => {
                if let Some(e) = self.poll_fail.borrow_mut().pop_front() {
                    return Err(e);
                }
                self.driver
                    .poll(task_id, remote_id.as_deref())
                    .map(VideoReply::Task)
            }
            VideoAction::Download { task_id, url, .. } => {
                if let Some(e) = self.download_fail.borrow_mut().pop_front() {
                    return Err(e);
                }
                self.driver
                    .download(task_id, url.as_deref())
                    .map(VideoReply::Bytes)
            }
            VideoAction::Cancel {
                task_id, remote_id, ..
            } => self
                .driver
                .cancel(task_id, remote_id.as_deref())
                .map(VideoReply::Task),
            // rev58: lightbox dismiss — no task row to touch, just record the action
            VideoAction::CloseLightbox { .. } => Ok(VideoReply::Task(
                MockVideoDriver::snapshot("close_lightbox", VideoStatus::Processing, 0),
            )),
        }
    }
}

fn video_cfg(bot: &Bot) -> serde_json::Value {
    json!({
        "botId": bot.id,
        "durationSec": 8,
        "aspect": "9:16",
        "prompt": "出一段视频",
        "timeoutSec": 30,
        "pollMs": 1,
        "busyRetries": 3,
    })
}

fn single(node_kind: NodeKind, cfg: serde_json::Value) -> Graph {
    Graph {
        nodes: vec![node("v", node_kind, cfg)],
        edges: vec![],
    }
}

/// Runs one single-node graph with the given node config and returns the executor.
fn run(store: &Store, project: &Project, graph: Graph, runner: &VideoRunner, now: i64) -> Executor {
    set_graph(store, &project.id, graph);
    let mut exec = exec_for(store, &project.id);
    exec.start(now, runner).unwrap();
    exec
}

// ---------------------------------------------------------------------------
// video_generate: happy path
// ---------------------------------------------------------------------------

#[test]
fn video_generate_submits_polls_downloads_and_writes_the_mp4() {
    let (store, project, bot) = setup("happy");
    let mp4 = fake_mp4(1080, 1920);
    let runner = VideoRunner::new();
    runner
        .snap(VideoStatus::Processing, 10, None)
        .snap(VideoStatus::Processing, 60, None)
        .snap(VideoStatus::Completed, 100, Some("https://cdn.example/v.mp4"))
        .download_ok(mp4.clone());

    let exec = run(
        &store,
        &project,
        single(NodeKind::VideoGenerate, video_cfg(&bot)),
        &runner,
        3_000,
    );

    assert_eq!(exec.state.runs["v"].state, NodeState::Done);
    let out = exec.state.runs["v"].output.clone().unwrap();
    assert_eq!(out["status"], "completed", "{out}");
    let file = out["file"].as_str().unwrap().to_string();
    assert!(file.starts_with("v-vt-"), "{file}");
    assert!(file.ends_with("-1.mp4"), "{file}");
    assert_eq!(out["video"]["taskId"], out["video"]["taskId"].as_str().unwrap());
    assert_eq!(out["video"]["progress"].as_u64(), Some(100));
    assert_eq!(out["video"]["durationSec"].as_u64(), Some(8));
    assert_eq!(out["video"]["aspect"], "9:16");
    // the driver reported no frame size: it is read from the mp4's tkhd box
    assert_eq!(out["video"]["width"].as_u64(), Some(1080), "{out}");
    assert_eq!(out["video"]["height"].as_u64(), Some(1920), "{out}");
    assert_eq!(
        out["video"]["url"],
        "https://cdn.example/v.mp4",
        "{out}"
    );

    // the artifact is on disk, byte-identical
    let written = store.read_artifact_bytes(&project.id, &file).unwrap();
    assert_eq!(written, mp4);

    // one row in video/tasks.json, completed
    let rows = tasks(&store, &project.id);
    assert_eq!(rows.len(), 1, "{rows:?}");
    let row = &rows[0];
    assert_eq!(row.status, VideoStatus::Completed);
    assert_eq!(row.progress, 100);
    assert_eq!(row.file.as_deref(), Some(file.as_str()));
    assert_eq!(row.account_id, "acc-1");
    assert_eq!(row.prompt, "出一段视频".to_string() + "");
    assert_eq!(row.aspect, "9:16");
    assert_eq!(row.width, 1080);
    assert_eq!(row.height, 1920);
    assert!(row.remote_id.is_some());

    // submit once, poll three times (until completed), download once
    assert_eq!(
        runner.actions(),
        vec!["submit", "poll", "poll", "poll", "download"]
    );

    // events: submitted -> progress -> completed -> artifact
    let ev = events_of(&store, &project.id, "node.video_task");
    assert!(ev.iter().any(|t| t.contains("submitted (8s, 9:16)")), "{ev:?}");
    assert!(ev.iter().any(|t| t.contains("processing 10%")), "{ev:?}");
    assert!(ev.iter().any(|t| t.contains("processing 60%")), "{ev:?}");
    assert!(ev.iter().any(|t| t.contains("completed:")), "{ev:?}");
    assert_eq!(events_of(&store, &project.id, "node.artifact").len(), 1);
}

#[test]
fn video_generate_prompt_comes_from_the_input_port_and_context_is_appended() {
    let (store, project, bot) = setup("prompt");
    let runner = VideoRunner::new();
    runner
        .snap(VideoStatus::Completed, 100, Some("https://cdn.example/v.mp4"))
        .download_ok(fake_mp4(1080, 1920));

    let mut cfg = video_cfg(&bot);
    cfg["prompt"] = json!("config 兜底文案");
    let graph = Graph {
        nodes: vec![
            node("t", NodeKind::InputText, json!({ "text": "画一只在月球上写代码的猫" })),
            node("c", NodeKind::InputText, json!({ "text": "9:16 竖屏，镜头缓慢推近" })),
            node("v", NodeKind::VideoGenerate, cfg),
        ],
        edges: vec![
            edge(("t", "out"), ("v", "prompt")),
            edge(("c", "out"), ("v", "context")),
        ],
    };
    let exec = run(&store, &project, graph, &runner, 3_000);
    assert_eq!(exec.state.runs["v"].state, NodeState::Done);
    let submits = runner.driver.submits();
    assert_eq!(submits.len(), 1);
    assert_eq!(
        submits[0].prompt,
        "画一只在月球上写代码的猫\n\n9:16 竖屏，镜头缓慢推近"
    );
}

// ---------------------------------------------------------------------------
// video_generate: busy / timeout / cancel / restart / download retry
// ---------------------------------------------------------------------------

#[test]
fn video_generate_busy_submit_retries_then_succeeds() {
    let (store, project, bot) = setup("busy-ok");
    let runner = VideoRunner::new();
    runner.submit_busy(2);
    runner
        .snap(VideoStatus::Completed, 100, Some("https://cdn.example/v.mp4"))
        .download_ok(fake_mp4(1080, 1920));

    let exec = run(
        &store,
        &project,
        single(NodeKind::VideoGenerate, video_cfg(&bot)),
        &runner,
        3_000,
    );
    assert_eq!(exec.state.runs["v"].state, NodeState::Done);
    assert_eq!(
        runner.actions(),
        vec!["submit", "submit", "submit", "poll", "download"]
    );
    let row = &tasks(&store, &project.id)[0];
    assert_eq!(row.status, VideoStatus::Completed);
    assert!(
        row.warnings.iter().any(|w| w.contains("submit busy")),
        "{:?}",
        row.warnings
    );
    assert_eq!(row.warnings.len(), 2, "{:?}", row.warnings);
}

#[test]
fn video_generate_busy_exhausted_fails_and_is_not_cached() {
    let (store, project, bot) = setup("busy-fail");
    // 3 retries per attempt, 2 attempts (maxAttempts = 2): 8 Busy replies exhaust both
    let runner = VideoRunner::new();
    runner.submit_busy(8);
    let cfg = video_cfg(&bot);
    let exec = run(
        &store,
        &project,
        single(NodeKind::VideoGenerate, cfg.clone()),
        &runner,
        3_000,
    );
    assert_eq!(exec.state.runs["v"].state, NodeState::Failed);
    let err = exec.state.runs["v"].error.clone().unwrap_or_default();
    assert!(err.contains("busy"), "{err}");
    assert_eq!(runner.count("submit"), 8, "{:?}", runner.actions());
    assert_eq!(runner.count("poll"), 0);
    // one failed row per attempt
    let rows = tasks(&store, &project.id);
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(rows.iter().all(|r| r.status == VideoStatus::Failed), "{rows:?}");
    assert!(!events_of(&store, &project.id, "node.retrying").is_empty());

    // drop state (graph changed) keep cache: a failed video must be resubmitted, not replayed
    let runner2 = VideoRunner::new();
    runner2
        .snap(VideoStatus::Completed, 100, Some("https://cdn.example/v.mp4"))
        .download_ok(fake_mp4(1080, 1920));
    let graph2 = Graph {
        nodes: vec![
            node("v", NodeKind::VideoGenerate, cfg),
            node("z", NodeKind::InputText, json!({ "text": "无关" })),
        ],
        edges: vec![],
    };
    set_graph(&store, &project.id, graph2);
    let mut exec2 = exec_for(&store, &project.id);
    exec2.start(3_500, &runner2).unwrap();
    assert_eq!(runner2.count("submit"), 1, "failed video was not served from cache");
    assert_eq!(exec2.state.runs["v"].state, NodeState::Done);
}

#[test]
fn video_generate_timeout_cancels_the_remote_and_fails_retryable() {
    let (store, project, bot) = setup("timeout");
    let runner = VideoRunner::new();
    // a single Processing snapshot repeats forever (MockVideoDriver repeats the last reply)
    runner.snap(VideoStatus::Processing, 30, None);
    let mut cfg = video_cfg(&bot);
    cfg["timeoutSec"] = json!(1);
    cfg["pollMs"] = json!(1);
    let exec = run(
        &store,
        &project,
        single(NodeKind::VideoGenerate, cfg),
        &runner,
        3_000,
    );
    assert_eq!(exec.state.runs["v"].state, NodeState::Failed);
    let err = exec.state.runs["v"].error.clone().unwrap_or_default();
    assert!(err.contains("timed out after 1s"), "{err}");
    // both attempts timed out and cancelled their remote task
    assert_eq!(runner.count("submit"), 2, "{:?}", runner.actions());
    assert_eq!(runner.count("cancel"), 2, "{:?}", runner.actions());
    assert_eq!(runner.count("close_lightbox"), 2, "timeout dismisses the lightbox: {:?}", runner.actions());
    assert_eq!(runner.count("download"), 0);
    let rows = tasks(&store, &project.id);
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(rows
        .iter()
        .all(|r| r.status == VideoStatus::Failed && r.error.as_deref().unwrap_or("").contains("timeout after 1s")));
    assert!(events_of(&store, &project.id, "node.video_task")
        .iter()
        .any(|t| t.contains("timeout after 1s")));
}

#[test]
fn video_generate_poll_snapshot_already_terminal_stops_polling() {
    // NOTE 2 (rev55): a poll snapshot that reports the task cancelled / interrupted on the site
    // is terminal — the loop stops at once instead of spinning until the deadline.
    for (tag, status, needle) in [
        ("poll-cancelled", VideoStatus::Cancelled, "cancelled on the site"),
        ("poll-interrupted", VideoStatus::Interrupted, "interrupted"),
    ] {
        let (store, project, bot) = setup(tag);
        let runner = VideoRunner::new();
        runner.snap(status, 40, None);
        let mut cfg = video_cfg(&bot);
        cfg["timeoutSec"] = json!(30);
        cfg["pollMs"] = json!(1);
        let started = std::time::Instant::now();
        let exec = run(
            &store,
            &project,
            single(NodeKind::VideoGenerate, cfg),
            &runner,
            3_000,
        );
        let elapsed = started.elapsed();
        assert!(
            elapsed < std::time::Duration::from_secs(5),
            "{tag}: spun to the 30s deadline instead of stopping ({elapsed:?})"
        );
        assert_eq!(exec.state.runs["v"].state, NodeState::Failed, "{tag}");
        let err = exec.state.runs["v"].error.clone().unwrap_or_default();
        assert!(err.contains(needle), "{tag}: {err}");
        assert!(runner.count("poll") <= 1, "{tag}: {:?}", runner.actions());
        assert_eq!(runner.count("download"), 0, "{tag}");
        let rows = tasks(&store, &project.id);
        assert_eq!(rows.len(), 1, "{tag}: {rows:?}");
        assert_eq!(rows[0].status, VideoStatus::Failed, "{tag}");
        assert!(
            rows[0].error.as_deref().unwrap_or("").contains(needle),
            "{tag}: {rows:?}"
        );
    }
}

#[test]
fn video_generate_busy_backoff_never_overshoots_the_deadline() {
    // NOTE 3 (rev55): the submit busy backoff (pollMs -> 2x -> ...) is clamped by the deadline.
    // 600ms -> 1.2s -> 2.4s under a 1s budget must time out after ~1s per attempt, not sleep
    // through the ladder (which would be ~8.4s for both attempts).
    let (store, project, bot) = setup("busy-deadline");
    let runner = VideoRunner::new();
    runner.submit_busy(8);
    let mut cfg = video_cfg(&bot);
    cfg["timeoutSec"] = json!(1);
    cfg["pollMs"] = json!(600);
    cfg["busyRetries"] = json!(3);
    let started = std::time::Instant::now();
    let exec = run(
        &store,
        &project,
        single(NodeKind::VideoGenerate, cfg),
        &runner,
        3_000,
    );
    let elapsed = started.elapsed();
    assert!(
        elapsed < std::time::Duration::from_secs(4),
        "backoff overshot the 1s deadline: {elapsed:?}"
    );
    assert_eq!(exec.state.runs["v"].state, NodeState::Failed);
    let err = exec.state.runs["v"].error.clone().unwrap_or_default();
    assert!(err.contains("timed out after 1s"), "{err}");
    // rev58: submit never returned a remote id — nothing to cancel on the site (the old code
    // clicked the page's stop button twice), and a submit failure never opened the lightbox
    // so it does not activate the account window to dismiss it either
    assert_eq!(runner.count("cancel"), 0, "no remote id -> no cancel: {:?}", runner.actions());
    assert_eq!(runner.count("close_lightbox"), 0, "submit phase opened no lightbox: {:?}", runner.actions());
    assert_eq!(runner.count("download"), 0);
    let rows = tasks(&store, &project.id);
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(
        rows.iter().all(|r| r.status == VideoStatus::Failed
            && r.error.as_deref().unwrap_or("").contains("timeout after 1s")),
        "{rows:?}"
    );
}

#[test]
fn video_generate_poll_sleep_never_overshoots_the_deadline() {
    // rev58 (rev55 NOTE): the poll sleep is clamped by the deadline — with a 5 s pollMs under
    // a 1 s budget the task must time out at ~1 s per attempt, not sleep the whole interval.
    let (store, project, bot) = setup("poll-deadline");
    let runner = VideoRunner::new();
    runner.snap(VideoStatus::Processing, 30, None);
    let mut cfg = video_cfg(&bot);
    cfg["timeoutSec"] = json!(1);
    cfg["pollMs"] = json!(5000);
    let started = std::time::Instant::now();
    let exec = run(
        &store,
        &project,
        single(NodeKind::VideoGenerate, cfg),
        &runner,
        3_000,
    );
    let elapsed = started.elapsed();
    assert!(
        elapsed < std::time::Duration::from_secs(5),
        "poll sleep overshot the 1s deadline: {elapsed:?}"
    );
    assert_eq!(exec.state.runs["v"].state, NodeState::Failed);
    let err = exec.state.runs["v"].error.clone().unwrap_or_default();
    assert!(err.contains("timed out after 1s"), "{err}");
    // one poll per attempt (the submit snapshot carries remote-1), then cancel + dismiss
    assert_eq!(runner.count("poll"), 2, "{:?}", runner.actions());
    assert_eq!(runner.count("cancel"), 2, "{:?}", runner.actions());
    assert_eq!(runner.count("close_lightbox"), 2, "{:?}", runner.actions());
    assert_eq!(runner.count("download"), 0);
}

#[test]
fn video_generate_cancel_still_sent_while_generating_without_remote_id() {
    // rev58 (review fix): in the v2 chat flow the submit reply carries no remote id — the uuid
    // only appears with the final video bubble. A timeout or a user cancel while the task is
    // still generating (poll phase, status Processing, remote_id None) must still click the
    // stop button; only the submit phase (status Submitting) has nothing to cancel.
    let (store, project, bot) = setup("no-rid-poll");
    let runner = VideoRunner::new();
    runner.submit_without_remote_id();
    runner.snap(VideoStatus::Processing, 30, None);
    let mut cfg = video_cfg(&bot);
    cfg["timeoutSec"] = json!(1);
    cfg["pollMs"] = json!(1);
    let exec = run(
        &store,
        &project,
        single(NodeKind::VideoGenerate, cfg),
        &runner,
        3_000,
    );
    assert_eq!(exec.state.runs["v"].state, NodeState::Failed);
    let err = exec.state.runs["v"].error.clone().unwrap_or_default();
    assert!(err.contains("timed out after 1s"), "{err}");
    assert_eq!(runner.count("cancel"), 2, "generating task is cancelled: {:?}", runner.actions());
    assert_eq!(runner.count("close_lightbox"), 2, "{:?}", runner.actions());
    assert_eq!(runner.count("download"), 0);

    // the same in the user-cancel path: stop raised on the first poll (flag seen on the next tick)
    let (store2, project2, bot2) = setup("no-rid-cancel");
    let r2 = VideoRunner::new();
    r2.submit_without_remote_id();
    r2.snap(VideoStatus::Processing, 20, None);
    r2.cancel_on("poll", &store2, &project2.id);
    let mut cfg2 = video_cfg(&bot2);
    cfg2["timeoutSec"] = json!(30);
    let exec2 = run(
        &store2,
        &project2,
        single(NodeKind::VideoGenerate, cfg2),
        &r2,
        3_000,
    );
    assert_eq!(exec2.state.runs["v"].state, NodeState::Cancelled);
    assert_eq!(r2.count("cancel"), 1, "user cancel still stops the site: {:?}", r2.actions());
    assert_eq!(r2.count("download"), 0);
}

#[test]
fn video_generate_failure_closes_the_lightbox() {
    // rev58 (rev56 NOTE): a failing poll (a site error here) leaves the lightbox the poll
    // opened — the failure path must dismiss it; a non-retryable error is not retried and
    // never cancels the remote.
    let (store, project, bot) = setup("fail-lightbox");
    let runner = VideoRunner::new();
    runner.snap(VideoStatus::Completed, 100, Some("https://cdn.example/v.mp4"));
    runner
        .poll_fail
        .borrow_mut()
        .push_back(VideoError::SiteChanged("poll: selector gone (script v3)".into()));
    let exec = run(
        &store,
        &project,
        single(NodeKind::VideoGenerate, video_cfg(&bot)),
        &runner,
        3_000,
    );
    assert_eq!(exec.state.runs["v"].state, NodeState::Failed);
    assert_eq!(runner.count("poll"), 1, "{:?}", runner.actions());
    assert_eq!(runner.count("close_lightbox"), 1, "failure dismisses the lightbox: {:?}", runner.actions());
    assert_eq!(runner.count("cancel"), 0, "a site change does not cancel: {:?}", runner.actions());
    assert_eq!(runner.count("download"), 0);
}

#[test]
fn video_generate_cancel_flag_marks_the_task_cancelled() {
    let (store, project, bot) = setup("cancel");
    let runner = VideoRunner::new();
    runner
        .snap(VideoStatus::Processing, 20, None)
        .snap(VideoStatus::Completed, 100, Some("https://cdn.example/v.mp4"))
        .download_ok(fake_mp4(1080, 1920));
    // the user hits Stop while the remote task is still processing: the first poll raises the
    // cancel flag, the next loop tick sees it and cancels the remote task
    runner.cancel_on("poll", &store, &project.id);
    let exec = run(
        &store,
        &project,
        single(NodeKind::VideoGenerate, video_cfg(&bot)),
        &runner,
        3_000,
    );
    assert_eq!(exec.state.runs["v"].state, NodeState::Cancelled);
    assert_eq!(runner.count("poll"), 1, "{:?}", runner.actions());
    assert_eq!(runner.count("cancel"), 1, "{:?}", runner.actions());
    assert_eq!(runner.count("download"), 0, "{:?}", runner.actions());
    let rows = tasks(&store, &project.id);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].status, VideoStatus::Cancelled);
    assert_eq!(rows[0].error.as_deref(), Some("cancelled by user"));
    assert!(
        events_of(&store, &project.id, "project.cancelled").len() == 1,
        "{:?}",
        events_of(&store, &project.id, "project.cancelled")
    );
}

#[test]
fn video_generate_restart_marks_unfinished_tasks_interrupted() {
    let (store, project, bot) = setup("restart");
    // a task left `processing` by a previous process
    let mut orphan = VideoTask::queued(
        "vt-orphan",
        &VideoSubmit {
            prompt: "旧任务".into(),
            first_frame: None,
            ref_images: vec![],
            duration_sec: 8,
            aspect: "9:16".into(),
            model: String::new(),
            account_id: "acc-1".into(),
            bot_id: bot.id.clone(),
            project_id: project.id.clone(),
            node_id: "v".into(),
            attempt: 1,
        },
        1_000,
    );
    orphan.status = VideoStatus::Processing;
    orphan.progress = 40;
    VideoTaskStore::new(store.clone(), &project.id)
        .put(&orphan)
        .unwrap();
    // a finished row must be left alone
    let mut done = orphan.clone();
    done.task_id = "vt-done".into();
    done.status = VideoStatus::Completed;
    VideoTaskStore::new(store.clone(), &project.id)
        .put(&done)
        .unwrap();

    let runner = VideoRunner::new();
    runner
        .snap(VideoStatus::Completed, 100, Some("https://cdn.example/v.mp4"))
        .download_ok(fake_mp4(1080, 1920));
    let exec = run(
        &store,
        &project,
        single(NodeKind::VideoGenerate, video_cfg(&bot)),
        &runner,
        3_000,
    );
    assert_eq!(exec.state.runs["v"].state, NodeState::Done);

    let all = VideoTaskStore::new(store.clone(), &project.id).load();
    let orphan = all.get("vt-orphan").unwrap();
    assert_eq!(orphan.status, VideoStatus::Interrupted);
    assert_eq!(orphan.error.as_deref(), Some("app restarted mid-task"));
    assert_eq!(orphan.progress, 40, "progress is kept as evidence");
    assert_eq!(all.get("vt-done").unwrap().status, VideoStatus::Completed);
    assert!(
        events_of(&store, &project.id, "node.video_task")
            .iter()
            .any(|t| t.contains("vt-orphan interrupted")),
        "{:?}",
        events_of(&store, &project.id, "node.video_task")
    );
    // the new run made its own task row
    assert_eq!(all.len(), 3, "{all:?}");
}

#[test]
fn video_generate_download_io_error_is_retried_twice() {
    let (store, project, bot) = setup("dl-retry");
    let runner = VideoRunner::new();
    runner
        .snap(VideoStatus::Completed, 100, Some("https://cdn.example/v.mp4"))
        .download_ok(fake_mp4(1080, 1920));
    runner
        .download_fail
        .borrow_mut()
        .push_back(VideoError::Io("connection reset".into()));
    runner
        .download_fail
        .borrow_mut()
        .push_back(VideoError::Io("connection reset".into()));
    let exec = run(
        &store,
        &project,
        single(NodeKind::VideoGenerate, video_cfg(&bot)),
        &runner,
        3_000,
    );
    assert_eq!(exec.state.runs["v"].state, NodeState::Done);
    assert_eq!(runner.count("download"), 3, "{:?}", runner.actions());
    let row = &tasks(&store, &project.id)[0];
    assert_eq!(row.status, VideoStatus::Completed);
    assert_eq!(
        row.warnings
            .iter()
            .filter(|w| w.contains("download failed"))
            .count(),
        2,
        "{:?}",
        row.warnings
    );
}

#[test]
fn video_generate_download_retry_sleep_is_clamped_by_the_deadline() {
    // rev60 (rev58 NOTE): the download Io retry sleep used to be a bare `sleep(poll_ms)` — with
    // a 5 s pollMs under a 1 s budget the two retries slept ~10 s before the third download.
    // Clamped by the generation deadline like the submit / poll sleeps, the retries stay inside
    // the 1 s budget instead of oversleeping it.
    let (store, project, bot) = setup("dl-deadline");
    let runner = VideoRunner::new();
    runner
        .snap(VideoStatus::Completed, 100, Some("https://cdn.example/v.mp4"))
        .download_ok(fake_mp4(1080, 1920));
    runner
        .download_fail
        .borrow_mut()
        .push_back(VideoError::Io("connection reset".into()));
    runner
        .download_fail
        .borrow_mut()
        .push_back(VideoError::Io("connection reset".into()));
    let mut cfg = video_cfg(&bot);
    cfg["timeoutSec"] = json!(1);
    cfg["pollMs"] = json!(5000);
    let started = std::time::Instant::now();
    let exec = run(
        &store,
        &project,
        single(NodeKind::VideoGenerate, cfg),
        &runner,
        3_000,
    );
    let elapsed = started.elapsed();
    assert!(
        elapsed < std::time::Duration::from_secs(3),
        "download retry sleep overshot the 1s deadline: {elapsed:?}"
    );
    assert_eq!(exec.state.runs["v"].state, NodeState::Done);
    assert_eq!(runner.count("download"), 3, "{:?}", runner.actions());
    let row = &tasks(&store, &project.id)[0];
    assert_eq!(row.status, VideoStatus::Completed);
    assert_eq!(
        row.warnings
            .iter()
            .filter(|w| w.contains("download failed"))
            .count(),
        2,
        "{:?}",
        row.warnings
    );
}

// ---------------------------------------------------------------------------
// video_generate: config errors + caching
// ---------------------------------------------------------------------------

#[test]
fn video_generate_config_errors_are_not_retried_and_never_reach_the_driver() {
    let (store, project, bot) = setup("cfg");
    let base = video_cfg(&bot);
    let cases: Vec<(&str, serde_json::Value, &str)> = vec![
        ("bad duration", json!({ "durationSec": 7 }), "durationSec"),
        ("bad aspect", json!({ "aspect": "1:1" }), "aspect"),
        ("bad timeout", json!({ "timeoutSec": 0 }), "timeoutSec"),
        ("bad poll", json!({ "pollMs": 0 }), "pollMs"),
        ("bad retries", json!({ "busyRetries": 9 }), "busyRetries"),
        ("no bot", json!({ "botId": "" }), "botId"),
        ("no prompt", json!({ "prompt": "" }), "prompt"),
    ];
    for (tag, patch, needle) in cases {
        let mut cfg = base.clone();
        for (k, v) in patch.as_object().unwrap() {
            cfg[k] = v.clone();
        }
        let runner = VideoRunner::new();
        let exec = run(
            &store,
            &project,
            single(NodeKind::VideoGenerate, cfg),
            &runner,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as i64,
        );
        assert_eq!(exec.state.runs["v"].state, NodeState::Failed, "{tag}");
        let err = exec.state.runs["v"].error.clone().unwrap_or_default();
        assert!(err.contains(needle), "{tag}: {err}");
        assert!(
            runner.actions().is_empty(),
            "{tag}: config error reached the driver: {:?}",
            runner.actions()
        );
        assert!(
            events_of(&store, &project.id, "node.retrying").is_empty(),
            "{tag}: config error was retried"
        );
    }
}

#[test]
fn video_generate_completed_video_is_cached_a_failed_one_is_not() {
    // (a) completed -> cached: same graph/config/inputs, second run makes no driver call
    {
        let (store, project, bot) = setup("cache-ok");
        let cfg = video_cfg(&bot);
        let r1 = VideoRunner::new();
        r1.snap(VideoStatus::Completed, 100, Some("https://cdn.example/v.mp4"))
            .download_ok(fake_mp4(1080, 1920));
        let exec = run(
            &store,
            &project,
            single(NodeKind::VideoGenerate, cfg.clone()),
            &r1,
            3_000,
        );
        assert_eq!(exec.state.runs["v"].state, NodeState::Done);
        let file1 = exec.state.runs["v"].output.clone().unwrap()["file"]
            .as_str()
            .unwrap()
            .to_string();

        set_graph(
            &store,
            &project.id,
            Graph {
                nodes: vec![
                    node("v", NodeKind::VideoGenerate, cfg),
                    node("z", NodeKind::InputText, json!({ "text": "无关" })),
                ],
                edges: vec![],
            },
        );
        let r2 = VideoRunner::new();
        let mut exec2 = exec_for(&store, &project.id);
        exec2.start(3_500, &r2).unwrap();
        assert!(r2.actions().is_empty(), "cached video hit the driver: {:?}", r2.actions());
        let out2 = exec2.state.runs["v"].output.clone().unwrap();
        assert_eq!(out2["file"].as_str(), Some(file1.as_str()), "{out2}");
        assert!(!events_of(&store, &project.id, "node.cache_hit").is_empty());
    }
    // (b) failed -> not cached: rerun submits again
    {
        let (store, project, bot) = setup("cache-fail");
        let cfg = video_cfg(&bot);
        let r1 = VideoRunner::new();
        r1.snap(VideoStatus::Failed, 0, None);
        let exec = run(
            &store,
            &project,
            single(NodeKind::VideoGenerate, cfg.clone()),
            &r1,
            3_000,
        );
        assert_eq!(exec.state.runs["v"].state, NodeState::Failed);
        assert!(r1.count("submit") >= 1);

        set_graph(
            &store,
            &project.id,
            Graph {
                nodes: vec![
                    node("v", NodeKind::VideoGenerate, cfg),
                    node("z", NodeKind::InputText, json!({ "text": "无关" })),
                ],
                edges: vec![],
            },
        );
        let r2 = VideoRunner::new();
        r2.snap(VideoStatus::Completed, 100, Some("https://cdn.example/v.mp4"))
            .download_ok(fake_mp4(1080, 1920));
        let mut exec2 = exec_for(&store, &project.id);
        exec2.start(3_500, &r2).unwrap();
        assert_eq!(r2.count("submit"), 1, "failed video was served from cache");
        assert_eq!(exec2.state.runs["v"].state, NodeState::Done);
    }
}

#[test]
fn video_generate_ref_images_are_passed_and_capped() {
    let (store, project, bot) = setup("refs");
    let runner = VideoRunner::new();
    runner
        .snap(VideoStatus::Completed, 100, Some("https://cdn.example/v.mp4"))
        .download_ok(fake_mp4(1080, 1920));
    let mut cfg = video_cfg(&bot);
    cfg["maxRefImages"] = json!(2);
    // (a) a JSON array of two names reaches the driver: an empty Transform template parses the
    // text into a real JSON array (a non-empty template would emit a string instead)
    let graph = Graph {
        nodes: vec![
            node("t", NodeKind::InputText, json!({ "text": "用这两张图做参考" })),
            node("rt", NodeKind::InputText, json!({ "text": "[\"a.png\",\"b.png\"]" })),
            node("r", NodeKind::Transform, json!({ "template": "" })),
            node("v", NodeKind::VideoGenerate, cfg.clone()),
        ],
        edges: vec![
            edge(("t", "out"), ("v", "prompt")),
            edge(("rt", "out"), ("r", "in")),
            edge(("r", "out"), ("v", "refImages")),
        ],
    };
    let exec = run(&store, &project, graph, &runner, 3_000);
    assert_eq!(exec.state.runs["v"].state, NodeState::Done);
    let submits = runner.driver.submits();
    assert_eq!(submits.len(), 1);
    assert_eq!(
        submits[0].ref_images,
        vec!["a.png".to_string(), "b.png".to_string()]
    );

    // (b) a string on the refImages port (a template with `{{in}}` emits text) is a config
    // error, never silently ignored
    let graph_str = Graph {
        nodes: vec![
            node("t", NodeKind::InputText, json!({ "text": "用这两张图做参考" })),
            node("rt", NodeKind::InputText, json!({ "text": "[\"a.png\",\"b.png\"]" })),
            node("r", NodeKind::Transform, json!({ "template": "\"{{in_str}}\"" })),
            node("v", NodeKind::VideoGenerate, cfg),
        ],
        edges: vec![
            edge(("t", "out"), ("v", "prompt")),
            edge(("rt", "out"), ("r", "in")),
            edge(("r", "out"), ("v", "refImages")),
        ],
    };
    let exec2 = run(&store, &project, graph_str, &runner, 3_500);
    assert_eq!(exec2.state.runs["v"].state, NodeState::Failed);
    let err = exec2.state.runs["v"].error.clone().unwrap_or_default();
    assert!(err.contains("refImages"), "{err}");
    assert_eq!(runner.count("submit"), 1, "config error reached the driver");

    // (c) the cap is enforced, not silently truncated
    let ok = ref_images_from(Some(&json!(["a.png", "b.png"])), 2).unwrap();
    assert_eq!(ok, vec!["a.png".to_string(), "b.png".to_string()]);
    let too_many = ref_images_from(Some(&json!(["a.png", "b.png", "c.png"])), 2);
    assert!(too_many.is_err(), "{too_many:?}");
    assert!(ref_images_from(Some(&json!("a.png")), 2).is_err());
}

// ---------------------------------------------------------------------------
// video_compose
// ---------------------------------------------------------------------------

/// `clips` is a `Json` port, so a text clip name goes through a `Transform` (Json out) that
/// emits it as a JSON string. Returns the two nodes + edges to wire into a compose graph.
fn clip_nodes(text: &str) -> (Node, Node) {
    (
        node("t", NodeKind::InputText, json!({ "text": text })),
        node("r", NodeKind::Transform, json!({ "template": "\"{{in_str}}\"" })),
    )
}

#[test]
fn video_compose_reports_missing_ffmpeg_and_bad_clips_as_config_errors() {
    let (store, project, bot) = setup("compose-cfg");
    let _ = &bot;
    // a real artifact so the clip check passes and the ffmpeg probe is reached
    let clip = store
        .write_artifact_bytes(&project.id, "v", "vt-1", 1, "mp4", &fake_mp4(1080, 1920))
        .unwrap();
    let clip_name = clip.file_name().unwrap().to_string_lossy().to_string();

    let runner = VideoRunner::new();
    let cfg = json!({ "aspect": "9:16", "height": 1920, "fps": 30, "fit": "contain", "ffmpegPath": "definitely-not-ffmpeg-xyz" });
    let (t, r) = clip_nodes(&clip_name);
    let graph = Graph {
        nodes: vec![t, r, node("v", NodeKind::VideoCompose, cfg)],
        edges: vec![edge(("t", "out"), ("r", "in")), edge(("r", "out"), ("v", "clips"))],
    };
    let exec = run(&store, &project, graph, &runner, 3_000);
    assert_eq!(exec.state.runs["v"].state, NodeState::Failed);
    let err = exec.state.runs["v"].error.clone().unwrap_or_default();
    assert!(err.contains("ffmpeg not found"), "{err}");
    assert!(runner.actions().is_empty());
    assert!(events_of(&store, &project.id, "node.retrying").is_empty());

    // missing clip file -> config error before any process is spawned
    let runner2 = VideoRunner::new();
    let (t2, r2) = clip_nodes("no-such-clip.mp4");
    let graph2 = Graph {
        nodes: vec![
            t2,
            r2,
            node(
                "v",
                NodeKind::VideoCompose,
                json!({ "aspect": "9:16", "height": 1920, "fps": 30, "fit": "contain" }),
            ),
        ],
        edges: vec![edge(("t", "out"), ("r", "in")), edge(("r", "out"), ("v", "clips"))],
    };
    let exec2 = run(&store, &project, graph2, &runner2, 4_000);
    assert_eq!(exec2.state.runs["v"].state, NodeState::Failed);
    let err2 = exec2.state.runs["v"].error.clone().unwrap_or_default();
    assert!(err2.contains("clip not found"), "{err2}");

    // bad fit value -> config error
    let runner3 = VideoRunner::new();
    let (t3, r3) = clip_nodes(&clip_name);
    let graph3 = Graph {
        nodes: vec![
            t3,
            r3,
            node(
                "v",
                NodeKind::VideoCompose,
                json!({ "aspect": "9:16", "height": 1920, "fps": 30, "fit": "stretch" }),
            ),
        ],
        edges: vec![edge(("t", "out"), ("r", "in")), edge(("r", "out"), ("v", "clips"))],
    };
    let exec3 = run(&store, &project, graph3, &runner3, 5_000);
    assert_eq!(exec3.state.runs["v"].state, NodeState::Failed);
    let err3 = exec3.state.runs["v"].error.clone().unwrap_or_default();
    assert!(err3.contains("fit must be contain or cover"), "{err3}");
}

#[test]
fn video_compose_accepts_a_single_video_object_from_an_upstream_node() {
    // clips may be a single `{file}` object (the `video` output of video_generate)
    let (store, project, bot) = setup("compose-obj");
    let runner = VideoRunner::new();
    runner
        .snap(VideoStatus::Completed, 100, Some("https://cdn.example/v.mp4"))
        .download_ok(fake_mp4(1080, 1920));
    let graph = Graph {
        nodes: vec![
            node("v", NodeKind::VideoGenerate, video_cfg(&bot)),
            node(
                "c",
                NodeKind::VideoCompose,
                json!({
                    "aspect": "9:16", "height": 1920, "fps": 30, "fit": "contain",
                    "ffmpegPath": "definitely-not-ffmpeg-xyz"
                }),
            ),
        ],
        edges: vec![edge(("v", "video"), ("c", "clips"))],
    };
    let exec = run(&store, &project, graph, &runner, 3_000);
    assert_eq!(exec.state.runs["v"].state, NodeState::Done);
    let gen = exec.state.runs["v"].output.clone().unwrap();
    assert_eq!(
        gen["video"]["file"].as_str(),
        gen["file"].as_str(),
        "the `video` port carries the artifact name: {gen}"
    );
    // the `{ file }` object was accepted as one clip: compose got past the clip check and
    // reached the ffmpeg probe instead of failing with a clips-shape error
    assert_eq!(exec.state.runs["c"].state, NodeState::Failed);
    let err = exec.state.runs["c"].error.clone().unwrap_or_default();
    assert!(err.contains("ffmpeg not found"), "{err}");
    assert!(!err.contains("clips must be"), "{err}");
    assert!(!err.contains("clip not found"), "{err}");
}

/// A stand-in "ffmpeg" that sleeps for ~3 s and only then drops a marker file: a `.cmd` waiting
/// on `ping` on Windows, a shell script on unix. Used to prove `video_compose` kills its child
/// at `timeoutSec` — a child that were only *abandoned* (not killed) would still write the
/// marker when its 3 s run completes. 3 s against a 1 s cap leaves 2 s of scheduling slack on
/// both sides (the kill must win by ~2 s, an abandoned child must finish ~2 s before the check).
fn hanging_ffmpeg(dir: &std::path::Path, marker: &std::path::Path) -> PathBuf {
    if cfg!(windows) {
        let p = dir.join("hang-ffmpeg.cmd");
        std::fs::write(
            &p,
            format!(
                "@echo off\r\nping -n 4 127.0.0.1 >nul\r\necho finished > \"{}\"\r\n",
                marker.display()
            ),
        )
        .unwrap();
        p
    } else {
        let p = dir.join("hang-ffmpeg.sh");
        std::fs::write(
            &p,
            format!("#!/bin/sh\nsleep 3\necho finished > '{}'\n", marker.display()),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        p
    }
}

#[test]
fn video_compose_kills_a_hanging_ffmpeg_at_timeout_sec() {
    let (store, project, bot) = setup("compose-timeout");
    let _ = &bot;
    let clip = store
        .write_artifact_bytes(&project.id, "v", "vt-1", 1, "mp4", &fake_mp4(1080, 1920))
        .unwrap();
    let clip_name = clip.file_name().unwrap().to_string_lossy().to_string();
    let bin_dir = temp_dir("compose-timeout-bin");
    let marker = bin_dir.join("finished.txt");
    let hang = hanging_ffmpeg(&bin_dir, &marker);
    let runner = VideoRunner::new();
    let cfg = json!({
        "aspect": "9:16", "height": 1920, "fps": 30, "fit": "contain",
        "ffmpegPath": hang.to_string_lossy(), "timeoutSec": 1
    });
    let (t, r) = clip_nodes(&clip_name);
    let graph = Graph {
        nodes: vec![t, r, node("v", NodeKind::VideoCompose, cfg)],
        edges: vec![edge(("t", "out"), ("r", "in")), edge(("r", "out"), ("v", "clips"))],
    };
    let started = std::time::Instant::now();
    let exec = run(&store, &project, graph, &runner, 6_000);
    let elapsed = started.elapsed();
    assert_eq!(exec.state.runs["v"].state, NodeState::Failed);
    let err = exec.state.runs["v"].error.clone().unwrap_or_default();
    assert!(err.contains("timed out after 1s and was killed"), "{err}");
    assert!(err.contains("timeoutSec"), "{err}");
    assert!(
        elapsed < std::time::Duration::from_secs(10),
        "the child was killed at the 1 s cap instead of being waited out: {elapsed:?}"
    );
    let left: Vec<String> = std::fs::read_dir(store.project_dir(&project.id).join("video"))
        .map(|d| {
            d.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().to_string())
                .filter(|n| n.starts_with("compose-"))
                .collect()
        })
        .unwrap_or_default();
    assert!(left.is_empty(), "compose tmp left behind after kill: {left:?}");
    assert!(events_of(&store, &project.id, "node.retrying").is_empty());
    // the child must be dead: if it were merely abandoned it would finish its ~3 s run and
    // drop the marker (wait past 3 s of script time before checking)
    assert!(!marker.exists(), "marker exists before the script could have finished");
    std::thread::sleep(std::time::Duration::from_millis(4000));
    assert!(
        !marker.exists(),
        "the child was left running instead of killed: it finished and wrote {}",
        marker.display()
    );
    let _ = std::fs::remove_dir_all(&bin_dir);
    eprintln!("[compose-timeout] killed at {elapsed:?} | {err}");
}

// ---------------------------------------------------------------------------
// video_compose: real ffmpeg (opt-in via MUSEDESK_TEST_FFMPEG)
// ---------------------------------------------------------------------------
/// Runs `bin args...` and returns trimmed stdout; panics with stderr on a non-zero exit.
fn real_cmd(bin: &std::path::Path, args: &[&str]) -> String {
    let out = std::process::Command::new(bin)
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("{}: {e}", bin.display()));
    assert!(
        out.status.success(),
        "{} {:?} failed: {}",
        bin.display(),
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Size of the non-black content box on the frame at `at` seconds into `file`, as measured
/// by ffmpeg's `cropdetect` (last `crop=W:H:X:Y` it logs).
fn real_content_box(ffmpeg: &std::path::Path, file: &std::path::Path, at: &str) -> (u32, u32) {
    let out = std::process::Command::new(ffmpeg)
        .args(["-hide_banner", "-ss", at, "-i"])
        .arg(file)
        .args(["-vf", "cropdetect=24:2:0", "-frames:v", "12", "-f", "null", "-"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "cropdetect failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let log = String::from_utf8_lossy(&out.stderr);
    let last = log
        .rsplit("crop=")
        .next()
        .and_then(|s| s.split_whitespace().next())
        .unwrap_or_else(|| panic!("no cropdetect line in: {log}"));
    let mut it = last.split(':');
    let w: u32 = it.next().and_then(|s| s.parse().ok()).expect("cropdetect width");
    let h: u32 = it.next().and_then(|s| s.parse().ok()).expect("cropdetect height");
    (w, h)
}

/// rgb24 of the top-left pixel of a 2x2 crop at `(x, y)` (even offsets; yuv420p `crop` wants
/// even sizes) on the first frame of `file`.
fn real_pixel(ffmpeg: &std::path::Path, file: &std::path::Path, x: u32, y: u32) -> (u8, u8, u8) {
    let out = std::process::Command::new(ffmpeg)
        .args(["-v", "error", "-i"])
        .arg(file)
        .args([
            "-vf",
            &format!("crop=2:2:{x}:{y}"),
            "-frames:v",
            "1",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgb24",
            "-",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "pixel probe failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout.len(), 12, "expected a 2x2 rgb24 block");
    (out.stdout[0], out.stdout[1], out.stdout[2])
}

/// Copies the fixture files into the project's artifacts dir, wires
/// InputText -> Transform (`{{in_json}}`) -> VideoCompose (plus a second InputText on `audio`
/// when given) and runs that graph once.
fn real_compose_run(
    tag: &str,
    ffmpeg: &str,
    fixtures: &std::path::Path,
    fit: &str,
    aspect: &str,
    height: u32,
    clips: &[&str],
    audio: Option<&str>,
    now: i64,
) -> (Executor, Store, Project) {
    let (store, project, _bot) = setup(tag);
    let artifacts = store.project_dir(&project.id).join("artifacts");
    std::fs::create_dir_all(&artifacts).unwrap();
    for f in clips.iter().chain(audio.iter()) {
        std::fs::copy(fixtures.join(*f), artifacts.join(*f)).unwrap();
    }
    let mut nodes = vec![
        node(
            "t",
            NodeKind::InputText,
            json!({ "text": serde_json::to_string(clips).unwrap() }),
        ),
        node("r", NodeKind::Transform, json!({ "template": "{{in_json}}" })),
        node(
            "v",
            NodeKind::VideoCompose,
            json!({
                "aspect": aspect, "height": height, "fps": 30, "fit": fit,
                "ffmpegPath": ffmpeg
            }),
        ),
    ];
    let mut edges = vec![
        edge(("t", "out"), ("r", "in")),
        edge(("r", "out"), ("v", "clips")),
    ];
    if let Some(a) = audio {
        nodes.push(node("a", NodeKind::InputText, json!({ "text": a })));
        edges.push(edge(("a", "out"), ("v", "audio")));
    }
    let runner = VideoRunner::new();
    let exec = run(&store, &project, Graph { nodes, edges }, &runner, now);
    (exec, store, project)
}

fn done_output(exec: &Executor) -> serde_json::Value {
    assert_eq!(
        exec.state.runs["v"].state,
        NodeState::Done,
        "compose failed: {:?}",
        exec.state.runs["v"].error
    );
    exec.state.runs["v"].output.clone().unwrap()
}

/// Real-ffmpeg compose is opt-in so plain `cargo test` stays hermetic. Point
/// `MUSEDESK_TEST_FFMPEG` at an ffmpeg.exe with `ffprobe.exe` next to it: the test then
/// generates two real clips with lavfi, runs the graph through the executor, and checks the
/// bytes ffmpeg actually produced — frame size read back from the mp4's tkhd, duration,
/// stream layout, and the content box (letterboxed for `contain`, full frame for `cover`),
/// plus the audio branch: a short tone is padded with silence (`apad`) to the picture length
/// and a long tone is cut there (`-shortest`), and the wall-clock cap: a real ffmpeg looped
/// under `-re` is killed at 1 s (`run_child_with_timeout`).
#[test]
fn video_compose_runs_real_ffmpeg_when_a_binary_is_provided() {
    let Ok(ffmpeg) = std::env::var("MUSEDESK_TEST_FFMPEG") else {
        eprintln!("skipped: MUSEDESK_TEST_FFMPEG is not set (real-ffmpeg compose is opt-in)");
        return;
    };
    let ffmpeg_path = PathBuf::from(&ffmpeg);
    assert!(ffmpeg_path.is_file(), "MUSEDESK_TEST_FFMPEG is not a file: {ffmpeg}");
    let ffprobe_path =
        ffmpeg_path.with_file_name(if cfg!(windows) { "ffprobe.exe" } else { "ffprobe" });
    assert!(
        ffprobe_path.is_file(),
        "ffprobe must sit next to ffmpeg: {}",
        ffprobe_path.display()
    );
    let s = |p: &std::path::Path| p.to_str().unwrap().to_string();

    // fixtures: A is 1080x1920 / 2 s (already the 9:16 canvas), B is 640x480 / 1.5 s (4:3 —
    // letterboxed by `contain`, cropped by `cover`), D is 640x480 gray with a red 100x100 box
    // in the top-left corner (tells cropped from stretched under `cover`), plus a 1 s and a
    // 4 s PCM tone in a .wav (so the output being aac proves the `-c:a aac` re-encode).
    let fx = temp_dir("compose-real-fx");
    let clip_a = fx.join("clipA.mp4");
    real_cmd(
        &ffmpeg_path,
        &[
            "-y", "-hide_banner", "-loglevel", "error",
            "-f", "lavfi", "-i", "testsrc=size=1080x1920:rate=30",
            "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=44100",
            "-t", "2", "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p",
            "-c:a", "aac", "-shortest", &s(&clip_a),
        ],
    );
    let clip_b = fx.join("clipB.mp4");
    real_cmd(
        &ffmpeg_path,
        &[
            "-y", "-hide_banner", "-loglevel", "error",
            "-f", "lavfi", "-i", "testsrc=size=640x480:rate=30",
            "-f", "lavfi", "-i", "sine=frequency=880:sample_rate=44100",
            "-t", "1.5", "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p",
            "-c:a", "aac", "-shortest", &s(&clip_b),
        ],
    );
    let clip_d = fx.join("clipD.mp4");
    real_cmd(
        &ffmpeg_path,
        &[
            "-y", "-hide_banner", "-loglevel", "error",
            "-f", "lavfi", "-i", "color=c=gray:size=640x480:rate=30",
            "-vf", "drawbox=x=0:y=0:w=100:h=100:color=red:t=fill",
            "-t", "1", "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p",
            &s(&clip_d),
        ],
    );
    let tone1 = fx.join("tone1.wav");
    real_cmd(
        &ffmpeg_path,
        &[
            "-y", "-hide_banner", "-loglevel", "error",
            "-f", "lavfi", "-i", "sine=frequency=220:sample_rate=44100",
            "-t", "1", "-c:a", "pcm_s16le", &s(&tone1),
        ],
    );
    let tone4 = fx.join("tone4.wav");
    real_cmd(
        &ffmpeg_path,
        &[
            "-y", "-hide_banner", "-loglevel", "error",
            "-f", "lavfi", "-i", "sine=frequency=330:sample_rate=44100",
            "-t", "4", "-c:a", "pcm_s16le", &s(&tone4),
        ],
    );

    let probe_streams = |file: &std::path::Path| {
        real_cmd(
            &ffprobe_path,
            &[
                "-v", "error",
                "-show_entries", "stream=codec_type,codec_name,duration",
                "-of", "csv=p=0",
                &s(file),
            ],
        )
    };

    // --- contain: two clips on the 1080x1920 canvas -----------------------------
    let (exec, store, project) = real_compose_run(
        "compose-real-contain", &ffmpeg, &fx, "contain", "9:16", 1920,
        &["clipA.mp4", "clipB.mp4"], None, 7_000,
    );
    let out = done_output(&exec);
    let file = out["file"].as_str().unwrap().to_string();
    assert!(file.starts_with("v-compose-1"), "{file}");
    assert_eq!(out["video"]["width"], 1080, "{out}");
    assert_eq!(out["video"]["height"], 1920, "{out}");
    assert_eq!(out["video"]["fit"], "contain", "{out}");
    let path = store
        .artifact_path(&project.id, &file)
        .expect("composed artifact on disk");
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(
        mp4_dimensions(&bytes),
        Some((1080, 1920)),
        "frame size read back from the real mp4's tkhd"
    );
    let probe = probe_streams(&path);
    let lines: Vec<&str> = probe.lines().collect();
    assert!(
        lines.iter().any(|l| l.starts_with("h264,video,")),
        "one h264 video stream: {probe}"
    );
    assert!(
        !lines.iter().any(|l| l.contains(",audio,")),
        "no audio were wired, so the output has none: {probe}"
    );
    assert!(
        lines.iter().any(|l| l.starts_with("h264,video,") && l.ends_with(",3.500000")),
        "2 s + 1.5 s concatenated: {probe}"
    );
    // cropdetect trims a few edge columns off the test pattern, so the box is ~1060x810
    // rather than exactly 1080x810 — what matters is the height: a 4:3 clip in a 9:16 canvas
    // is letterboxed to 1080x810, not stretched to 1080x1920.
    let (cw, ch) = real_content_box(&ffmpeg_path, &path, "2.3");
    assert!(cw >= 1040, "contain content spans the width: {cw}x{ch}");
    assert!(
        (800..=816).contains(&ch),
        "contain letterboxes the 4:3 clip (~1080x810), got {cw}x{ch}"
    );
    let frames = real_cmd(
        &ffprobe_path,
        &["-v", "error", "-show_entries", "stream=nb_frames", "-of", "csv=p=0", &s(&path)],
    );
    assert_eq!(frames.trim(), "105", "30 fps x 3.5 s = 105 frames: {frames}");
    eprintln!("[real-ffmpeg contain] {file} 1080x1920 box {cw}x{ch} frames {frames} | {probe}");
    let tasks = events_of(&store, &project.id, "node.video_task");
    assert!(
        tasks.iter().any(|t| t.contains("composed") && t.contains("(1080x1920, contain)")),
        "{tasks:?}"
    );
    let tmp_left: Vec<String> = std::fs::read_dir(store.project_dir(&project.id).join("video"))
        .map(|d| {
            d.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().to_string())
                .filter(|n| n.starts_with("compose-"))
                .collect()
        })
        .unwrap_or_default();
    assert!(tmp_left.is_empty(), "compose tmp left behind: {tmp_left:?}");

    // --- cover: the same clips fill the canvas (4:3 clip is cropped, not padded) --
    let (exec, store, project) = real_compose_run(
        "compose-real-cover", &ffmpeg, &fx, "cover", "9:16", 1920,
        &["clipA.mp4", "clipB.mp4"], None, 8_000,
    );
    let out = done_output(&exec);
    assert_eq!(out["video"]["fit"], "cover", "{out}");
    let file = out["file"].as_str().unwrap().to_string();
    let path = store.artifact_path(&project.id, &file).unwrap();
    assert_eq!(mp4_dimensions(&std::fs::read(&path).unwrap()), Some((1080, 1920)));
    let probe = probe_streams(&path);
    assert!(
        probe.lines().any(|l| l.starts_with("h264,video,") && l.ends_with(",3.500000")),
        "{probe}"
    );
    let (cw, ch) = real_content_box(&ffmpeg_path, &path, "2.3");
    assert!(
        cw >= 1040 && ch >= 1900,
        "cover fills the canvas with no bars, got {cw}x{ch}"
    );
    eprintln!("[real-ffmpeg cover] {file} box {cw}x{ch} | {probe}");
    let tasks = events_of(&store, &project.id, "node.video_task");
    assert!(
        tasks.iter().any(|t| t.contains("composed") && t.contains("(1080x1920, cover)")),
        "{tasks:?}"
    );

    // --- cover crops instead of stretching ---------------------------------------
    // clipD (4:3) carries a red 100x100 box at (0,0). `cover` scales it to 2560x1920 and
    // crops the centre 1080x1920, so the box (scaled x 0..400) falls outside the crop and
    // pixel (4,4) stays gray; a stretched scale would keep the box at the top-left and
    // paint (4,4) red.
    let (exec, store, project) = real_compose_run(
        "compose-real-covercrop", &ffmpeg, &fx, "cover", "9:16", 1920,
        &["clipD.mp4"], None, 8_500,
    );
    let out = done_output(&exec);
    let file = out["file"].as_str().unwrap().to_string();
    let path = store.artifact_path(&project.id, &file).unwrap();
    let (r, g, b) = real_pixel(&ffmpeg_path, &path, 4, 4);
    assert!(
        r.abs_diff(g) <= 16 && g.abs_diff(b) <= 16 && (96..=160).contains(&g),
        "cover crops the 4:3 clip (box cut off -> pixel (4,4) gray), got rgb({r},{g},{b})"
    );
    eprintln!("[real-ffmpeg cover-crop] {file} pixel(4,4)=rgb({r},{g},{b})");

    // --- audio: a 1 s tone under a 2 s clip is padded with silence (apad) --------
    let (exec, store, project) = real_compose_run(
        "compose-real-audio", &ffmpeg, &fx, "contain", "9:16", 1920,
        &["clipA.mp4"], Some("tone1.wav"), 9_000,
    );
    let out = done_output(&exec);
    let file = out["file"].as_str().unwrap().to_string();
    let path = store.artifact_path(&project.id, &file).unwrap();
    let probe = probe_streams(&path);
    let lines: Vec<&str> = probe.lines().collect();
    assert!(
        lines.iter().any(|l| l.starts_with("aac,audio,")),
        "audio is re-encoded to aac: {probe}"
    );
    assert!(
        lines.iter().any(|l| l.starts_with("h264,video,") && l.ends_with(",2.000000")),
        "the video keeps its 2 s: {probe}"
    );
    let tone1_len: f64 = lines
        .iter()
        .find(|l| l.starts_with("aac,audio,"))
        .and_then(|l| l.rsplit(',').next())
        .and_then(|v| v.parse().ok())
        .unwrap();
    assert!(
        (1.95..=2.3).contains(&tone1_len),
        "the 1 s tone is padded with silence to the 2 s picture: {probe}"
    );
    let fmt = real_cmd(
        &ffprobe_path,
        &["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0", &s(&path)],
    );
    assert!(fmt.starts_with("2.0"), "container is 2 s: {fmt}");
    eprintln!("[real-ffmpeg audio 1s] {file} tone1={tone1_len:.3}s | {probe}");

    // --- audio: a 4 s tone is cut to the 2 s picture (`-shortest`) ---------------
    let (exec, store, project) = real_compose_run(
        "compose-real-audiolong", &ffmpeg, &fx, "contain", "9:16", 1920,
        &["clipA.mp4"], Some("tone4.wav"), 10_000,
    );
    let out = done_output(&exec);
    let file = out["file"].as_str().unwrap().to_string();
    let path = store.artifact_path(&project.id, &file).unwrap();
    let probe = probe_streams(&path);
    let lines: Vec<&str> = probe.lines().collect();
    let tone4_len: f64 = lines
        .iter()
        .find(|l| l.starts_with("aac,audio,"))
        .and_then(|l| l.rsplit(',').next())
        .and_then(|v| v.parse().ok())
        .unwrap();
    assert!(
        (1.95..=2.3).contains(&tone4_len),
        "the 4 s tone is cut to the 2 s picture: {probe}"
    );
    assert!(
        lines.iter().any(|l| l.starts_with("h264,video,") && l.ends_with(",2.000000")),
        "video stays 2 s: {probe}"
    );
    let fmt = real_cmd(
        &ffprobe_path,
        &["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0", &s(&path)],
    );
    assert!(fmt.starts_with("2.0"), "container is 2 s (tone cut to the picture): {fmt}");
    eprintln!("[real-ffmpeg audio 4s] {file} tone4={tone4_len:.3}s | {probe}");

    // --- timeout: a real ffmpeg held open past the cap is killed, not waited out ----
    // `-re` paces the looped 2 s clip at 1x, so this child would otherwise run forever; the
    // 1 s cap must return TimedOut instead of blocking the node.
    let mut hang = std::process::Command::new(&ffmpeg_path);
    hang.args(["-hide_banner", "-loglevel", "error", "-re", "-stream_loop", "-1", "-i"])
        .arg(&clip_a)
        .args(["-f", "null", "-"]);
    let started = std::time::Instant::now();
    let outcome = run_child_with_timeout(&mut hang, std::time::Duration::from_secs(1)).unwrap();
    let elapsed = started.elapsed();
    match outcome {
        ChildOutcome::TimedOut { secs, .. } => assert_eq!(secs, 1),
        ChildOutcome::Exited { status, stderr } => panic!(
            "the looped -re child should outlive the 1 s cap, it exited with {status}: {}",
            String::from_utf8_lossy(&stderr)
        ),
    }
    assert!(
        elapsed < std::time::Duration::from_secs(10),
        "killed at the cap: {elapsed:?}"
    );
    eprintln!("[real-ffmpeg timeout] killed after {elapsed:?}");
}
