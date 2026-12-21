//! P8.36: video generation / composition — the muse2api async-task architecture, desktop side.
//!
//! muse2api splits the work into `api` (create / poll / download), `services` (task table,
//! timeouts, busy retries, restart -> interrupted), `accounts` (one account, one concurrency) and
//! `drivers` (mock / browser / http). MuseDesk keeps that split:
//!
//! - `VideoTask` + `VideoStatus` + `VideoTaskStore` — the task table persisted at
//!   `projects/<id>/video/tasks.json` (`queued -> submitting -> processing -> downloading ->
//!   completed | failed | cancelled | interrupted`; a non-terminal task found on load becomes
//!   `interrupted`, like muse2api's TaskManager after a restart).
//! - `VideoDriver` — the atomic actions (`submit` / `poll` / `cancel` / `download`); the executor
//!   owns the loop, the budget and the retries. `MockVideoDriver` is the offline driver used by
//!   the tests; the desktop shell implements the same actions against the account webview.
//! - `ComposeConfig` + `compose_filter_graph` / `compose_args` — local ffmpeg composition that
//!   never stretches a frame: `force_original_aspect_ratio=decrease` + `pad` (contain) or
//!   `increase` + `crop` (cover).
//! - `run_child_with_timeout` — the wall-clock cap (`config.timeoutSec`, default 120 s) around
//!   the compose child: `-af apad` is unbounded, so a hung ffmpeg must be killed, not waited on.

use musedesk_core::graph::fnv1a64;
use musedesk_core::store::{atomic_write, Store};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Durations the site offers (`5 / 6 / 8 / 10` s).
pub const VIDEO_DURATIONS: [u32; 4] = [5, 6, 8, 10];
/// Aspect ratios the site offers.
pub const VIDEO_ASPECTS: [&str; 2] = ["9:16", "16:9"];
pub const DEFAULT_VIDEO_TIMEOUT_SEC: u64 = 600;
pub const MIN_VIDEO_TIMEOUT_SEC: u64 = 1;
pub const MAX_VIDEO_TIMEOUT_SEC: u64 = 1800;
pub const DEFAULT_VIDEO_POLL_MS: u64 = 3000;
pub const MIN_VIDEO_POLL_MS: u64 = 1;
pub const MAX_VIDEO_POLL_MS: u64 = 60_000;
pub const DEFAULT_BUSY_RETRIES: u32 = 3;
pub const MAX_BUSY_RETRIES: u32 = 5;
pub const DEFAULT_MAX_REF_IMAGES: usize = 3;
pub const MAX_REF_IMAGES_CEILING: usize = 4;
/// Busy backoff ceiling (2 s, 4 s, 8 s ... capped here).
pub const MAX_BUSY_BACKOFF_MS: u64 = 8_000;
/// Download retries after the first attempt (Io errors only).
pub const DOWNLOAD_RETRIES: u32 = 2;

pub const COMPOSE_FITS: [&str; 2] = ["contain", "cover"];
pub const DEFAULT_COMPOSE_HEIGHT: u32 = 1920;
pub const DEFAULT_COMPOSE_FPS: u32 = 30;
/// rev64: wall-clock cap for the ffmpeg child of `video_compose` (`config.timeoutSec`). The
/// audio branch uses `-af apad`, an *unbounded* filter: `-shortest` is what ends it, so a build
/// that does not honour `-shortest` there (or a stuck ffmpeg) would write frames until the disk
/// fills. The cap is the backstop that does not depend on ffmpeg semantics.
pub const DEFAULT_COMPOSE_TIMEOUT_SEC: u64 = 120;
pub const MIN_COMPOSE_TIMEOUT_SEC: u64 = 1;
pub const MAX_COMPOSE_TIMEOUT_SEC: u64 = 3600;

// ---------------------------------------------------------------------------
// task model
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VideoStatus {
    Queued,
    Submitting,
    Processing,
    Downloading,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
}

impl VideoStatus {
    pub fn as_str(&self) -> &'static str {
        use VideoStatus::*;
        match self {
            Queued => "queued",
            Submitting => "submitting",
            Processing => "processing",
            Downloading => "downloading",
            Completed => "completed",
            Failed => "failed",
            Cancelled => "cancelled",
            Interrupted => "interrupted",
        }
    }

    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            VideoStatus::Completed
                | VideoStatus::Failed
                | VideoStatus::Cancelled
                | VideoStatus::Interrupted
        )
    }
}

/// One video task (the row stored in `video/tasks.json` and the `video` port value).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct VideoTask {
    pub task_id: String,
    #[serde(default)]
    pub project_id: String,
    #[serde(default)]
    pub node_id: String,
    #[serde(default)]
    pub attempt: u32,
    #[serde(default)]
    pub account_id: String,
    #[serde(default)]
    pub bot_id: String,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub duration_sec: u32,
    #[serde(default)]
    pub aspect: String,
    #[serde(default)]
    pub model: String,
    pub status: VideoStatus,
    #[serde(default)]
    pub progress: u8,
    #[serde(default)]
    pub remote_id: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub completed_at: Option<i64>,
}

impl VideoTask {
    /// A fresh task in `queued` for `submit`, keyed by the executor-generated id.
    pub fn queued(task_id: &str, submit: &VideoSubmit, now: i64) -> Self {
        Self {
            task_id: task_id.to_string(),
            project_id: submit.project_id.clone(),
            node_id: submit.node_id.clone(),
            attempt: submit.attempt,
            account_id: submit.account_id.clone(),
            bot_id: submit.bot_id.clone(),
            prompt: submit.prompt.clone(),
            duration_sec: submit.duration_sec,
            aspect: submit.aspect.clone(),
            model: submit.model.clone(),
            status: VideoStatus::Queued,
            progress: 0,
            remote_id: None,
            url: None,
            file: None,
            width: 0,
            height: 0,
            duration_ms: 0,
            error: None,
            warnings: Vec::new(),
            created_at: now,
            updated_at: now,
            completed_at: None,
        }
    }

    /// A bare snapshot row: what a driver reports back for `poll` / `cancel` — only the live
    /// fields are set, the executor keeps its own request fields (`absorb_video` merges them).
    pub fn snapshot(task_id: &str, status: VideoStatus, progress: u8) -> Self {
        Self {
            task_id: task_id.to_string(),
            project_id: String::new(),
            node_id: String::new(),
            attempt: 0,
            account_id: String::new(),
            bot_id: String::new(),
            prompt: String::new(),
            duration_sec: 0,
            aspect: String::new(),
            model: String::new(),
            status,
            progress,
            remote_id: None,
            url: None,
            file: None,
            width: 0,
            height: 0,
            duration_ms: 0,
            error: None,
            warnings: Vec::new(),
            created_at: 0,
            updated_at: 0,
            completed_at: None,
        }
    }
}

/// What the executor hands to `VideoAction::Submit`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct VideoSubmit {
    pub prompt: String,
    #[serde(default)]
    pub first_frame: Option<String>,
    #[serde(default)]
    pub ref_images: Vec<String>,
    pub duration_sec: u32,
    pub aspect: String,
    #[serde(default)]
    pub model: String,
    pub account_id: String,
    #[serde(default)]
    pub bot_id: String,
    pub project_id: String,
    pub node_id: String,
    #[serde(default)]
    pub attempt: u32,
}

/// One atomic driver action (mirrors muse2api's create / poll / cancel / media download).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum VideoAction {
    Submit(VideoSubmit),
    Poll {
        task_id: String,
        account_id: String,
        remote_id: Option<String>,
    },
    Download {
        task_id: String,
        account_id: String,
        remote_id: Option<String>,
        url: Option<String>,
    },
    Cancel {
        task_id: String,
        account_id: String,
        remote_id: Option<String>,
    },
    /// P8.38 (rev58): dismiss the video lightbox the poll opened — no task context, used after
    /// a failure / timeout (the desktop download path closes its own lightbox after reading the
    /// bytes, so the executor does not send this after a successful download).
    CloseLightbox {
        account_id: String,
    },
}

impl VideoAction {
    /// Short label used by tests / events (`submit`, `poll`, `download`, `cancel`, `close_lightbox`).
    pub fn label(&self) -> &'static str {
        match self {
            VideoAction::Submit(_) => "submit",
            VideoAction::Poll { .. } => "poll",
            VideoAction::Download { .. } => "download",
            VideoAction::Cancel { .. } => "cancel",
            VideoAction::CloseLightbox { .. } => "close_lightbox",
        }
    }
}

/// Reply of one action: a task snapshot for `Submit` / `Poll` / `Cancel` / `CloseLightbox`,
/// the mp4 bytes for `Download`.
#[derive(Debug, Clone, PartialEq)]
pub enum VideoReply {
    Task(VideoTask),
    Bytes(Vec<u8>),
}

/// Failure classes. Only `Busy` / `Timeout` / `Io` are worth a retry (a config error, a site
/// change or an expired login cannot be fixed by resubmitting the same request).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VideoError {
    Busy(String),
    Timeout(String),
    SiteChanged(String),
    Auth(String),
    Cancelled,
    Io(String),
    Config(String),
}

impl VideoError {
    pub fn kind(&self) -> &'static str {
        match self {
            VideoError::Busy(_) => "busy",
            VideoError::Timeout(_) => "timeout",
            VideoError::SiteChanged(_) => "site_changed",
            VideoError::Auth(_) => "auth",
            VideoError::Cancelled => "cancelled",
            VideoError::Io(_) => "io",
            VideoError::Config(_) => "config",
        }
    }

    pub fn message(&self) -> &str {
        match self {
            VideoError::Busy(m)
            | VideoError::Timeout(m)
            | VideoError::SiteChanged(m)
            | VideoError::Auth(m)
            | VideoError::Io(m)
            | VideoError::Config(m) => m,
            VideoError::Cancelled => "cancelled",
        }
    }

    pub fn retryable(&self) -> bool {
        matches!(
            self,
            VideoError::Busy(_) | VideoError::Timeout(_) | VideoError::Io(_)
        )
    }
}

impl std::fmt::Display for VideoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.kind(), self.message())
    }
}

/// The atomic-actions contract a shell (or the mock) implements. `poll` returns the current
/// snapshot; `download` returns the mp4 bytes.
pub trait VideoDriver {
    fn submit(&self, req: &VideoSubmit) -> Result<VideoTask, VideoError>;
    fn poll(&self, task_id: &str, remote_id: Option<&str>) -> Result<VideoTask, VideoError>;
    fn cancel(&self, task_id: &str, remote_id: Option<&str>) -> Result<VideoTask, VideoError>;
    fn download(&self, task_id: &str, url: Option<&str>) -> Result<Vec<u8>, VideoError>;
}

/// Scripted offline driver (the muse2api `mock` driver). `poll` pops from `polls`; an empty
/// queue repeats the last scripted reply so a test can write `completed` once and poll forever.
pub struct MockVideoDriver {
    polls: Mutex<VecDeque<Result<VideoTask, VideoError>>>,
    downloads: Mutex<VecDeque<Result<Vec<u8>, VideoError>>>,
    submits: Mutex<Vec<VideoSubmit>>,
    cancels: Mutex<Vec<String>>,
    next: Mutex<u32>,
}

impl MockVideoDriver {
    pub fn new() -> Self {
        Self {
            polls: Mutex::new(VecDeque::new()),
            downloads: Mutex::new(VecDeque::new()),
            submits: Mutex::new(Vec::new()),
            cancels: Mutex::new(Vec::new()),
            next: Mutex::new(0),
        }
    }

    pub fn push_poll(&self, r: Result<VideoTask, VideoError>) -> &Self {
        self.polls.lock().unwrap().push_back(r);
        self
    }

    pub fn push_download(&self, r: Result<Vec<u8>, VideoError>) -> &Self {
        self.downloads.lock().unwrap().push_back(r);
        self
    }

    pub fn submits(&self) -> Vec<VideoSubmit> {
        self.submits.lock().unwrap().clone()
    }

    pub fn cancels(&self) -> Vec<String> {
        self.cancels.lock().unwrap().clone()
    }

    /// A snapshot helper for scripts: `snap("vt-x", Processing, 40)`.
    pub fn snapshot(task_id: &str, status: VideoStatus, progress: u8) -> VideoTask {
        let mut t = VideoTask::queued(
            task_id,
            &VideoSubmit {
                prompt: String::new(),
                first_frame: None,
                ref_images: Vec::new(),
                duration_sec: 8,
                aspect: "9:16".into(),
                model: String::new(),
                account_id: String::new(),
                bot_id: String::new(),
                project_id: String::new(),
                node_id: String::new(),
                attempt: 0,
            },
            0,
        );
        t.status = status;
        t.progress = progress;
        t
    }
}

impl Default for MockVideoDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl VideoDriver for MockVideoDriver {
    fn submit(&self, req: &VideoSubmit) -> Result<VideoTask, VideoError> {
        self.submits.lock().unwrap().push(req.clone());
        let mut n = self.next.lock().unwrap();
        *n += 1;
        let remote = format!("remote-{}", *n);
        let mut t = VideoTask::queued(&remote, req, 0);
        t.status = VideoStatus::Processing;
        t.remote_id = Some(remote);
        Ok(t)
    }

    fn poll(&self, _task_id: &str, _remote_id: Option<&str>) -> Result<VideoTask, VideoError> {
        let mut q = self.polls.lock().unwrap();
        if q.len() > 1 {
            q.pop_front().unwrap()
        } else {
            match q.front() {
                Some(Ok(t)) => Ok(t.clone()),
                Some(Err(e)) => Err(e.clone()),
                None => Err(VideoError::Config("mock: no scripted poll reply".into())),
            }
        }
    }

    fn cancel(&self, task_id: &str, _remote_id: Option<&str>) -> Result<VideoTask, VideoError> {
        self.cancels.lock().unwrap().push(task_id.to_string());
        Ok(Self::snapshot(task_id, VideoStatus::Cancelled, 0))
    }

    fn download(&self, _task_id: &str, _url: Option<&str>) -> Result<Vec<u8>, VideoError> {
        let mut q = self.downloads.lock().unwrap();
        if q.len() > 1 {
            q.pop_front().unwrap()
        } else {
            match q.front() {
                Some(Ok(b)) => Ok(b.clone()),
                Some(Err(e)) => Err(e.clone()),
                None => Err(VideoError::Config("mock: no scripted download".into())),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// task table
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
struct VideoTasksFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    tasks: BTreeMap<String, VideoTask>,
}

/// `projects/<id>/video/tasks.json`. Every mutation rewrites the file atomically, so a crash
/// leaves either the old or the new table — and the next load turns any non-terminal row into
/// `interrupted`.
#[derive(Debug, Clone)]
pub struct VideoTaskStore {
    store: Store,
    project_id: String,
}

impl VideoTaskStore {
    pub fn new(store: Store, project_id: &str) -> Self {
        Self {
            store,
            project_id: project_id.to_string(),
        }
    }

    pub fn path(&self) -> PathBuf {
        self.store
            .project_dir(&self.project_id)
            .join("video")
            .join("tasks.json")
    }

    pub fn load(&self) -> BTreeMap<String, VideoTask> {
        match std::fs::read_to_string(self.path()) {
            Ok(text) => serde_json::from_str::<VideoTasksFile>(&text)
                .map(|f| f.tasks)
                .unwrap_or_default(),
            Err(_) => BTreeMap::new(),
        }
    }

    pub fn save(&self, tasks: &BTreeMap<String, VideoTask>) -> io::Result<()> {
        let f = VideoTasksFile {
            version: 1,
            tasks: tasks.clone(),
        };
        let text = serde_json::to_string_pretty(&f)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
        atomic_write(&self.path(), text.as_bytes())
    }

    pub fn get(&self, task_id: &str) -> Option<VideoTask> {
        self.load().get(task_id).cloned()
    }

    pub fn put(&self, task: &VideoTask) -> io::Result<()> {
        let mut tasks = self.load();
        tasks.insert(task.task_id.clone(), task.clone());
        self.save(&tasks)
    }

    /// muse2api's TaskManager marks unfinished tasks `interrupted` after a restart. Returns the
    /// ids it flipped (empty = nothing to do, no write).
    pub fn recover_interrupted(&self, now: i64) -> io::Result<Vec<String>> {
        let mut tasks = self.load();
        let mut changed = Vec::new();
        for (id, t) in tasks.iter_mut() {
            if !t.status.is_terminal() {
                t.status = VideoStatus::Interrupted;
                t.error = Some("app restarted mid-task".into());
                t.updated_at = now;
                changed.push(id.clone());
            }
        }
        if !changed.is_empty() {
            self.save(&tasks)?;
        }
        Ok(changed)
    }
}

/// Deterministic task id for one (project, node, attempt, start time): `vt-<8 hex>`.
pub fn task_id(project_id: &str, node_id: &str, attempt: u32, now: i64) -> String {
    let raw = format!("{project_id}|{node_id}|{attempt}|{now}");
    format!("vt-{:08x}", fnv1a64(raw.as_bytes()) as u32)
}

// ---------------------------------------------------------------------------
// node config
// ---------------------------------------------------------------------------

fn cfg_u64(cfg: &Value, key: &str, default: u64) -> Result<u64, String> {
    match cfg.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v
            .as_u64()
            .ok_or_else(|| format!("config.{key} must be a non-negative integer, got {v}")),
    }
}

fn cfg_str(cfg: &Value, key: &str, default: &str) -> Result<String, String> {
    match cfg.get(key) {
        None | Some(Value::Null) => Ok(default.to_string()),
        Some(Value::String(s)) => Ok(s.clone()),
        Some(other) => Err(format!("config.{key} must be a string, got {other}")),
    }
}

/// Validated `video_generate` config.
#[derive(Debug, Clone, PartialEq)]
pub struct VideoConfig {
    pub bot_id: String,
    pub model: String,
    pub duration_sec: u32,
    pub aspect: String,
    pub prompt: String,
    pub timeout_sec: u64,
    pub poll_ms: u64,
    pub busy_retries: u32,
    pub max_ref_images: usize,
}

impl VideoConfig {
    pub fn from_node(cfg: &Value) -> Result<Self, String> {
        let bot_id = cfg_str(cfg, "botId", "")?;
        let model = cfg_str(cfg, "model", "")?;
        let prompt = cfg_str(cfg, "prompt", "")?;
        let aspect = cfg_str(cfg, "aspect", "9:16")?;
        if !VIDEO_ASPECTS.contains(&aspect.as_str()) {
            return Err(format!(
                "config.aspect must be one of 9:16 / 16:9, got {aspect:?}"
            ));
        }
        let duration = cfg_u64(cfg, "durationSec", 8)?;
        if !VIDEO_DURATIONS.contains(&(duration as u32)) || duration > u32::MAX as u64 {
            return Err(format!(
                "config.durationSec must be one of 5 / 6 / 8 / 10, got {duration}"
            ));
        }
        let timeout_sec = cfg_u64(cfg, "timeoutSec", DEFAULT_VIDEO_TIMEOUT_SEC)?;
        if !(MIN_VIDEO_TIMEOUT_SEC..=MAX_VIDEO_TIMEOUT_SEC).contains(&timeout_sec) {
            return Err(format!(
                "config.timeoutSec must be within {MIN_VIDEO_TIMEOUT_SEC}..={MAX_VIDEO_TIMEOUT_SEC}, got {timeout_sec}"
            ));
        }
        let poll_ms = cfg_u64(cfg, "pollMs", DEFAULT_VIDEO_POLL_MS)?;
        if !(MIN_VIDEO_POLL_MS..=MAX_VIDEO_POLL_MS).contains(&poll_ms) {
            return Err(format!(
                "config.pollMs must be within {MIN_VIDEO_POLL_MS}..={MAX_VIDEO_POLL_MS}, got {poll_ms}"
            ));
        }
        let busy_retries = cfg_u64(cfg, "busyRetries", DEFAULT_BUSY_RETRIES as u64)?;
        if busy_retries > MAX_BUSY_RETRIES as u64 {
            return Err(format!(
                "config.busyRetries must be <= {MAX_BUSY_RETRIES}, got {busy_retries}"
            ));
        }
        let max_ref = cfg_u64(cfg, "maxRefImages", DEFAULT_MAX_REF_IMAGES as u64)?;
        if max_ref > MAX_REF_IMAGES_CEILING as u64 {
            return Err(format!(
                "config.maxRefImages must be <= {MAX_REF_IMAGES_CEILING}, got {max_ref}"
            ));
        }
        Ok(Self {
            bot_id,
            model,
            duration_sec: duration as u32,
            aspect,
            prompt,
            timeout_sec,
            poll_ms,
            busy_retries: busy_retries as u32,
            max_ref_images: max_ref as usize,
        })
    }
}

/// `refImages` port value: JSON array of strings (paths / data URLs / artifact names).
pub fn ref_images_from(v: Option<&Value>, max: usize) -> Result<Vec<String>, String> {
    let arr = match v {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(a)) => a,
        Some(other) => return Err(format!("refImages must be a JSON array of strings, got {other}")),
    };
    if arr.len() > max {
        return Err(format!(
            "refImages has {} item(s), config.maxRefImages is {max}",
            arr.len()
        ));
    }
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        match item.as_str() {
            Some(s) if !s.trim().is_empty() => out.push(s.to_string()),
            Some(_) => return Err("refImages must not contain empty strings".into()),
            None => return Err(format!("refImages must contain only strings, got {item}")),
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// mp4 dimensions (tkhd) — used to record the real frame size next to the task
// ---------------------------------------------------------------------------

fn find_box<'a>(data: &'a [u8], name: &[u8; 4]) -> Option<&'a [u8]> {
    let mut i = 0usize;
    while i + 8 <= data.len() {
        let size = u32::from_be_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]) as usize;
        let typ = &data[i + 4..i + 8];
        let (hdr, end) = if size == 1 {
            if i + 16 > data.len() {
                return None;
            }
            let big = u64::from_be_bytes(data[i + 8..i + 16].try_into().ok()?) as usize;
            (16usize, i.checked_add(big)?)
        } else if size == 0 {
            (8usize, data.len())
        } else {
            (8usize, i.checked_add(size)?)
        };
        if end > data.len() || end <= i + hdr {
            return None;
        }
        if typ == name {
            return Some(&data[i + hdr..end]);
        }
        i = end;
    }
    None
}

/// Frame size from the first `trak`'s `tkhd` box (`moov/trak/tkhd`, last 8 bytes = 16.16 fixed
/// width / height). `None` for anything that is not an mp4 or has a zero size.
pub fn mp4_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let moov = find_box(bytes, b"moov")?;
    let trak = find_box(moov, b"trak")?;
    let tkhd = find_box(trak, b"tkhd")?;
    if tkhd.len() < 8 {
        return None;
    }
    let n = tkhd.len();
    let w = u32::from_be_bytes(tkhd[n - 8..n - 4].try_into().ok()?) >> 16;
    let h = u32::from_be_bytes(tkhd[n - 4..].try_into().ok()?) >> 16;
    if w == 0 || h == 0 {
        None
    } else {
        Some((w, h))
    }
}

// ---------------------------------------------------------------------------
// compose (local ffmpeg)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct ComposeConfig {
    pub aspect: String,
    pub height: u32,
    pub fps: u32,
    pub fit: String,
    pub ffmpeg_path: String,
    /// Wall-clock cap for one ffmpeg run (`config.timeoutSec`, default 120 s).
    pub timeout_sec: u64,
}

impl ComposeConfig {
    pub fn from_node(cfg: &Value) -> Result<Self, String> {
        let aspect = cfg_str(cfg, "aspect", "9:16")?;
        if !VIDEO_ASPECTS.contains(&aspect.as_str()) {
            return Err(format!(
                "config.aspect must be one of 9:16 / 16:9, got {aspect:?}"
            ));
        }
        let height = cfg_u64(cfg, "height", DEFAULT_COMPOSE_HEIGHT as u64)?;
        if height < 16 || height > 4320 {
            return Err(format!("config.height must be within 16..=4320, got {height}"));
        }
        let fps = cfg_u64(cfg, "fps", DEFAULT_COMPOSE_FPS as u64)?;
        if fps < 1 || fps > 120 {
            return Err(format!("config.fps must be within 1..=120, got {fps}"));
        }
        let fit = cfg_str(cfg, "fit", "contain")?;
        if !COMPOSE_FITS.contains(&fit.as_str()) {
            return Err(format!(
                "config.fit must be contain or cover, got {fit:?}"
            ));
        }
        let ffmpeg_path = cfg_str(cfg, "ffmpegPath", "")?;
        let timeout_sec = cfg_u64(cfg, "timeoutSec", DEFAULT_COMPOSE_TIMEOUT_SEC)?;
        if timeout_sec < MIN_COMPOSE_TIMEOUT_SEC || timeout_sec > MAX_COMPOSE_TIMEOUT_SEC {
            return Err(format!(
                "config.timeoutSec must be within {MIN_COMPOSE_TIMEOUT_SEC}..={MAX_COMPOSE_TIMEOUT_SEC}, got {timeout_sec}"
            ));
        }
        Ok(Self {
            aspect,
            height: height as u32,
            fps: fps as u32,
            fit,
            ffmpeg_path,
            timeout_sec,
        })
    }

    /// Output canvas `(width, height)`: even numbers, derived from the aspect + height only —
    /// the frame is never stretched to fit.
    pub fn size(&self) -> (u32, u32) {
        let h = self.height as u64;
        let w = if self.aspect == "16:9" {
            h * 16 / 9
        } else {
            h * 9 / 16
        };
        let even = |n: u64| -> u32 {
            let n = n.max(2);
            if n % 2 == 0 {
                n as u32
            } else {
                (n - 1).max(2) as u32
            }
        };
        (even(w), even(h))
    }
}

/// Per-clip scale/pad (contain) or scale/crop (cover) filter — the only two ways a frame is
/// fitted. Both go through `force_original_aspect_ratio`, so the picture keeps its proportions;
/// there is no bare `scale=W:H` anywhere in this module's output.
pub fn compose_clip_filter(idx: usize, width: u32, height: u32, fit: &str) -> Result<String, String> {
    let w = width;
    let h = height;
    match fit {
        "contain" => Ok(format!(
            "[{idx}:v]scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1[v{idx}]"
        )),
        "cover" => Ok(format!(
            "[{idx}:v]scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h},setsar=1[v{idx}]"
        )),
        other => Err(format!("unsupported fit: {other}")),
    }
}

/// `filter_complex` graph for `n` clips: each clip is fitted, then concatenated (`concat` keeps
/// every segment at the same W×H, so the join is seamless).
pub fn compose_filter_graph(
    n: usize,
    width: u32,
    height: u32,
    fit: &str,
) -> Result<String, String> {
    if n == 0 {
        return Err("video_compose: at least one clip is required".into());
    }
    let mut parts = Vec::with_capacity(n + 1);
    for i in 0..n {
        parts.push(compose_clip_filter(i, width, height, fit)?);
    }
    if n == 1 {
        parts.push("[v0]null[vout]".to_string());
    } else {
        let ins: String = (0..n).map(|i| format!("[v{i}]")).collect();
        parts.push(format!("{ins}concat=n={n}:v=1:a=0[vout]"));
    }
    Ok(parts.join(";"))
}

/// ffmpeg arguments (program path excluded) for `inputs` + optional `audio` -> `out`.
pub fn compose_args(
    inputs: &[PathBuf],
    audio: Option<&Path>,
    out: &Path,
    cfg: &ComposeConfig,
) -> Result<Vec<String>, String> {
    if inputs.is_empty() {
        return Err("video_compose: at least one clip is required".into());
    }
    let (w, h) = cfg.size();
    let graph = compose_filter_graph(inputs.len(), w, h, &cfg.fit)?;
    let mut args: Vec<String> = vec!["-y".into(), "-hide_banner".into(), "-loglevel".into(), "error".into()];
    for p in inputs {
        args.push("-i".into());
        args.push(p.to_string_lossy().to_string());
    }
    let audio_idx = if let Some(a) = audio {
        args.push("-i".into());
        args.push(a.to_string_lossy().to_string());
        Some(inputs.len())
    } else {
        None
    };
    args.push("-filter_complex".into());
    args.push(graph);
    args.push("-map".into());
    args.push("[vout]".into());
    if let Some(i) = audio_idx {
        args.push("-map".into());
        args.push(format!("{i}:a?"));
        // apad: a track shorter than the concatenated picture is padded with silence so the
        // audio stream spans the whole video; `-shortest` still cuts a longer track at the
        // picture's end (and is what stops the infinite pad).
        args.push("-af".into());
        args.push("apad".into());
        args.push("-c:a".into());
        args.push("aac".into());
        args.push("-shortest".into());
    }
    args.push("-c:v".into());
    args.push("libx264".into());
    args.push("-preset".into());
    args.push("veryfast".into());
    args.push("-pix_fmt".into());
    args.push("yuv420p".into());
    args.push("-r".into());
    args.push(cfg.fps.to_string());
    args.push("-movflags".into());
    args.push("+faststart".into());
    args.push(out.to_string_lossy().to_string());
    Ok(args)
}

/// How a child process ended when run under [`run_child_with_timeout`].
#[derive(Debug)]
pub enum ChildOutcome {
    Exited {
        status: std::process::ExitStatus,
        stderr: Vec<u8>,
    },
    /// The deadline passed: the child was killed and reaped, `secs` is the cap that fired.
    TimedOut { secs: u64, stderr: Vec<u8> },
}

/// Why [`run_child_with_timeout`] could not even get to an outcome. Each variant keeps its own
/// message so the executor can name the failing step instead of calling everything "not found".
#[derive(Debug)]
pub enum ChildError {
    /// `spawn` itself failed (no such program, not executable, ...).
    Spawn(String),
    /// the `%TEMP%` stderr log could not be created.
    Log(String),
    /// `kill()` at the deadline failed and the child did not exit on its own either.
    Kill(String),
    /// `try_wait` failed.
    Wait(String),
}

/// Runs `cmd` to completion or until `timeout`, whichever comes first (`rev64`).
///
/// `Command::output()` waits forever, which is the wrong tool for the compose child: `-af apad`
/// is an unbounded filter and `-shortest` is the only thing that ends it, so an ffmpeg that
/// ignores `-shortest` (or just hangs) would write frames until the disk fills. This helper
/// polls `try_wait` like the video poll loops do and `kill()` + `wait()`s at the deadline.
/// A failing `kill()` is not swallowed: if the child actually exited in the meantime its status
/// is taken (`Exited`), otherwise the call returns `ChildError::Kill` instead of blocking in
/// `wait()` — the helper always returns.
///
/// stderr is captured into a temp file instead of a pipe: a pipe needs a draining thread, and
/// an orphaned grandchild holding the write end would block that drain even after `kill`.
/// stdout is discarded, stdin is null (ffmpeg would otherwise read the console).
pub fn run_child_with_timeout(
    cmd: &mut std::process::Command,
    timeout: std::time::Duration,
) -> Result<ChildOutcome, ChildError> {
    use std::io::Read;
    use std::process::Stdio;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Instant, SystemTime, UNIX_EPOCH};

    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let log_path = std::env::temp_dir().join(format!(
        "musedesk-child-{}-{}-{}.log",
        std::process::id(),
        seq,
        nanos
    ));
    let log = std::fs::File::create(&log_path).map_err(|e| {
        ChildError::Log(format!(
            "cannot create stderr log {}: {e}",
            log_path.display()
        ))
    })?;
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(log));
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let _ = std::fs::remove_file(&log_path);
            return Err(ChildError::Spawn(e.to_string()));
        }
    };
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    match child.kill() {
                        Ok(()) => {
                            let _ = child.wait();
                            break None;
                        }
                        Err(e) => {
                            // the child may have exited between `try_wait` and `kill`: take
                            // that status if so, otherwise report instead of blocking in wait()
                            if let Ok(Some(status)) = child.try_wait() {
                                break Some(status);
                            }
                            let _ = std::fs::remove_file(&log_path);
                            return Err(ChildError::Kill(e.to_string()));
                        }
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = std::fs::remove_file(&log_path);
                return Err(ChildError::Wait(e.to_string()));
            }
        }
    };
    let mut stderr = Vec::new();
    if let Ok(mut f) = std::fs::File::open(&log_path) {
        let _ = f.read_to_end(&mut stderr);
    }
    let _ = std::fs::remove_file(&log_path);
    match status {
        Some(status) => Ok(ChildOutcome::Exited { status, stderr }),
        None => Ok(ChildOutcome::TimedOut {
            secs: timeout.as_secs(),
            stderr,
        }),
    }
}

/// Base64 for the `project_artifact_media` IPC reply (the desktop crate has no base64 dep; the
/// runtime already carries one).
pub fn b64_encode(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Decodes the base64 the in-page download script hands back (`window.__musedeskVideoDl`).
pub fn b64_decode(text: &str) -> Result<Vec<u8>, String> {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD
        .decode(text.as_bytes())
        .map_err(|e| format!("bad base64 from the video page: {e}"))
}

/// MIME type by artifact extension (for `<video>` / `<audio>` / `<img>` previews).
pub fn artifact_mime(name: &str) -> &'static str {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "m4a" => "audio/mp4",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_keeps_the_aspect_and_stays_even() {
        let c = ComposeConfig::from_node(&serde_json::json!({"aspect":"9:16","height":1920})).unwrap();
        assert_eq!(c.size(), (1080, 1920));
        let c = ComposeConfig::from_node(&serde_json::json!({"aspect":"16:9","height":1080})).unwrap();
        assert_eq!(c.size(), (1920, 1080));
        let c = ComposeConfig::from_node(&serde_json::json!({"aspect":"9:16","height":1919})).unwrap();
        let (w, h) = c.size();
        assert_eq!(h % 2, 0);
        assert_eq!(w % 2, 0);
    }

    #[test]
    fn clip_filter_never_stretches() {
        for fit in ["contain", "cover"] {
            let f = compose_clip_filter(0, 1080, 1920, fit).unwrap();
            assert!(f.contains("force_original_aspect_ratio"), "{f}");
            assert!(!f.contains("scale=1080:1920,"), "bare stretch in {f}");
            assert!(f.ends_with("[v0]"), "{f}");
        }
        assert!(compose_clip_filter(0, 1080, 1920, "stretch").is_err());
    }

    #[test]
    fn filter_graph_concats_every_clip() {
        let g = compose_filter_graph(2, 1080, 1920, "contain").unwrap();
        assert!(g.contains("[0:v]scale=1080:1920:force_original_aspect_ratio=decrease"));
        assert!(g.contains("[1:v]scale=1080:1920:force_original_aspect_ratio=decrease"));
        assert!(g.contains("[v0][v1]concat=n=2:v=1:a=0[vout]"), "{g}");
        let one = compose_filter_graph(1, 1920, 1080, "cover").unwrap();
        assert!(one.contains("force_original_aspect_ratio=increase"));
        assert!(one.contains("[v0]null[vout]"), "{one}");
    }

    #[test]
    fn args_map_the_filter_and_audio() {
        let cfg = ComposeConfig::from_node(&serde_json::json!({})).unwrap();
        let args = compose_args(
            &[PathBuf::from("a.mp4"), PathBuf::from("b.mp4")],
            Some(Path::new("m.mp3")),
            Path::new("out.mp4"),
            &cfg,
        )
        .unwrap();
        let joined = args.join(" ");
        assert!(joined.contains("-filter_complex"));
        assert!(joined.contains("-map [vout]"));
        assert!(joined.contains("-map 2:a?"));
        assert!(joined.contains("libx264"));
        assert!(joined.ends_with("out.mp4"));
        assert!(joined.contains("force_original_aspect_ratio=decrease"), "{joined}");
        assert!(!joined.contains("scale=1080:1920,"), "bare stretch: {joined}");
        // rev63: the audio branch pads a short track with silence and still cuts a long one
        assert!(joined.contains("-af apad"), "{joined}");
        assert!(joined.contains("-shortest"), "{joined}");
        assert!(!joined.contains("-an"), "{joined}");
        // ... and no audio input means neither the pad nor `-shortest`
        let video_only =
            compose_args(&[PathBuf::from("a.mp4")], None, Path::new("out.mp4"), &cfg).unwrap();
        let joined = video_only.join(" ");
        assert!(!joined.contains("apad"), "{joined}");
        assert!(!joined.contains("-shortest"), "{joined}");
    }

    #[test]
    fn compose_timeout_defaults_and_is_validated() {
        let cfg = ComposeConfig::from_node(&serde_json::json!({})).unwrap();
        assert_eq!(cfg.timeout_sec, DEFAULT_COMPOSE_TIMEOUT_SEC);
        assert_eq!(cfg.timeout_sec, 120);
        let cfg = ComposeConfig::from_node(&serde_json::json!({"timeoutSec": 30})).unwrap();
        assert_eq!(cfg.timeout_sec, 30);
        let too_small =
            ComposeConfig::from_node(&serde_json::json!({"timeoutSec": 0})).unwrap_err();
        assert!(too_small.contains("timeoutSec"), "{too_small}");
        let too_big =
            ComposeConfig::from_node(&serde_json::json!({"timeoutSec": 99999})).unwrap_err();
        assert!(too_big.contains("timeoutSec"), "{too_big}");
        // the palette default matches what `from_node` falls back to
        let info = musedesk_core::catalog::node_catalog()
            .into_iter()
            .find(|k| k.kind == "video_compose")
            .expect("video_compose is in the catalog");
        assert_eq!(info.default_config["timeoutSec"], 120);
        let from_defaults = ComposeConfig::from_node(&info.default_config).unwrap();
        assert_eq!(from_defaults.timeout_sec, 120);
    }

    #[test]
    fn tkhd_dimensions_are_read_from_a_synthetic_mp4() {
        // ftyp + moov(trak(tkhd(1080x1920)))
        let mut tkhd_payload = vec![0u8; 84]; // version/flags + v0 fields, last 8 = w/h
        let n = tkhd_payload.len();
        tkhd_payload[n - 8..n - 4].copy_from_slice(&(1080u32 << 16).to_be_bytes());
        tkhd_payload[n - 4..].copy_from_slice(&(1920u32 << 16).to_be_bytes());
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
        assert_eq!(mp4_dimensions(&file), Some((1080, 1920)));
        assert_eq!(mp4_dimensions(b"not an mp4"), None);
    }
}
