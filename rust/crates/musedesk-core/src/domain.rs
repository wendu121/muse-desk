use serde::{Deserialize, Serialize};

pub type Id = String;

fn default_true() -> bool {
    true
}

fn default_max_dispatches() -> u32 {
    24
}

// ---------------------------------------------------------------------------
// Bot
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum BotRole {
    Lead,
    Worker,
    Reviewer,
    Judge,
    Custom,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Bot {
    pub id: Id,
    pub account_id: Id,
    pub name: String,
    pub role: BotRole,
    #[serde(default)]
    pub role_card: String,
    #[serde(default)]
    pub output_format: String,
    #[serde(default)]
    pub private_memory: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
}

// ---------------------------------------------------------------------------
// Graph
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct Graph {
    #[serde(default)]
    pub nodes: Vec<Node>,
    #[serde(default)]
    pub edges: Vec<Edge>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    pub id: Id,
    #[serde(rename = "type")]
    pub kind: NodeKind,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub config: serde_json::Value,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    InputText,
    InputFile,
    BotChat,
    BotPool,
    /// P8.35: OpenMausBot-style group chat — several bots take turns over one shared transcript,
    /// an optional reviewer answers with a `VERDICT:` line and can send the round back.
    GroupChat,
    /// P8.36: site video generation as an async task (muse2api-style submit -> poll -> download).
    VideoGenerate,
    /// P8.36: local ffmpeg composition (clips -> one mp4, aspect-preserving contain / cover).
    VideoCompose,
    MergeConcat,
    MergeVote,
    MergeJudge,
    BranchIf,
    LoopMap,
    HumanGate,
    Transform,
    OutputFile,
    TriggerSchedule,
    Subgraph,
}

impl NodeKind {
    /// Every kind, in the order the UI palette shows them.
    pub const ALL: [NodeKind; 17] = [
        NodeKind::InputText,
        NodeKind::InputFile,
        NodeKind::BotChat,
        NodeKind::BotPool,
        NodeKind::GroupChat,
        NodeKind::VideoGenerate,
        NodeKind::VideoCompose,
        NodeKind::MergeConcat,
        NodeKind::MergeVote,
        NodeKind::MergeJudge,
        NodeKind::BranchIf,
        NodeKind::LoopMap,
        NodeKind::HumanGate,
        NodeKind::Transform,
        NodeKind::OutputFile,
        NodeKind::TriggerSchedule,
        NodeKind::Subgraph,
    ];

    /// Wire name (matches the serde `snake_case` representation).
    pub fn as_str(&self) -> &'static str {
        use NodeKind::*;
        match self {
            InputText => "input_text",
            InputFile => "input_file",
            BotChat => "bot_chat",
            BotPool => "bot_pool",
            GroupChat => "group_chat",
            VideoGenerate => "video_generate",
            VideoCompose => "video_compose",
            MergeConcat => "merge_concat",
            MergeVote => "merge_vote",
            MergeJudge => "merge_judge",
            BranchIf => "branch_if",
            LoopMap => "loop_map",
            HumanGate => "human_gate",
            Transform => "transform",
            OutputFile => "output_file",
            TriggerSchedule => "trigger_schedule",
            Subgraph => "subgraph",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PortType {
    Text,
    Json,
    Any,
}

impl PortType {
    pub fn as_str(&self) -> &'static str {
        use PortType::*;
        match self {
            Text => "text",
            Json => "json",
            Any => "any",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub struct PortRef {
    pub node: Id,
    pub port: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Edge {
    pub from: PortRef,
    pub to: PortRef,
}

/// Declarative port table: `(inputs, outputs)` where each port is `(name, type)`.
pub fn node_ports(kind: NodeKind) -> (&'static [(&'static str, PortType)], &'static [(&'static str, PortType)]) {
    use NodeKind::*;
    use PortType::*;
    match kind {
        InputText => (&[], &[("out", Text)]),
        // P7.1: `input_file` emits the file's text on `out`. It used to be the only `File`
        // port, and since `validate` only lets `Any` accept a mismatched type, the node could
        // only reach `output_file.content` / `human_gate.in` / `subgraph.in` — never `bot_chat`
        // or `transform`. `Text` is what the executor actually produces (`{ out: <text> }`).
        InputFile => (&[], &[("out", Text)]),
        BotChat => (&[("task", Text), ("context", Text)], &[("out", Text)]),
        BotPool => (&[("task", Text), ("context", Text)], &[("out", Json)]),
        // P8.35: `out` is the rendered transcript (every turn labelled), `transcript` the same
        // thing as JSON for a downstream node that wants `verdict` / `rounds` / per-turn entries.
        GroupChat => (&[("task", Text), ("context", Text)], &[("out", Text), ("transcript", Json)]),
        // P8.36: `video` is the task snapshot (status / progress / file / width / height / aspect),
        // `file` the artifact name of the downloaded mp4. `firstFrame` / `refImages` are optional.
        VideoGenerate => (
            &[("prompt", Text), ("firstFrame", Text), ("refImages", Json), ("context", Text)],
            &[("video", Json), ("file", Text)],
        ),
        // P8.36: `clips` is a JSON array of artifact names / absolute paths (strings or
        // `{ "file": "...", "fit": "contain" | "cover" }`); `audio` is an optional artifact / path.
        VideoCompose => (&[("clips", Json), ("audio", Text)], &[("video", Json), ("file", Text)]),
        MergeConcat => (&[("candidates", Json)], &[("out", Text)]),
        MergeVote => (&[("candidates", Json)], &[("out", Json)]),
        MergeJudge => (&[("candidates", Json), ("criteria", Text)], &[("out", Text)]),
        BranchIf => (&[("in", Text)], &[("true", Text), ("false", Text)]),
        LoopMap => (&[("list", Json), ("template", Text)], &[("out", Json)]),
        HumanGate => (&[("in", Any)], &[("out", Any)]),
        Transform => (&[("in", Text)], &[("out", Json)]),
        OutputFile => (&[("content", Any)], &[]),
        TriggerSchedule => (&[], &[("out", Text)]),
        Subgraph => (&[("in", Any)], &[("out", Any)]),
    }
}

// ---------------------------------------------------------------------------
// Project
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ProjectStatus {
    Idle,
    Running,
    Paused,
    Completed,
    Failed,
    /// Stopped by the user (`GraphInput::Cancel`). Terminal like `Completed` / `Failed`: a
    /// cancelled project does not dispatch again (create a new project to run the graph again).
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: Id,
    pub name: String,
    #[serde(default)]
    pub brief: String,
    #[serde(default)]
    pub goal: String,
    #[serde(default)]
    pub rolling_summary: String,
    #[serde(default)]
    pub member_bot_ids: Vec<Id>,
    pub graph: Graph,
    #[serde(default = "default_project_status")]
    pub status: ProjectStatus,
    #[serde(default)]
    pub require_human_approval: bool,
    #[serde(default = "default_max_dispatches")]
    pub max_dispatches: u32,
    #[serde(default)]
    pub dispatches: u32,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub completed_at: Option<i64>,
}

fn default_project_status() -> ProjectStatus {
    ProjectStatus::Idle
}

// ---------------------------------------------------------------------------
// Task / Artifact / Event
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Queued,
    Blocked,
    Running,
    WaitingReview,
    Done,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: Id,
    pub project_id: Id,
    pub title: String,
    #[serde(default)]
    pub brief: String,
    pub assignee_bot_id: Id,
    #[serde(default)]
    pub depends_on: Vec<Id>,
    pub status: TaskStatus,
    #[serde(default)]
    pub attempt: u32,
    #[serde(default = "default_max_attempts")]
    pub max_attempts: u32,
    #[serde(default)]
    pub input_artifact_ids: Vec<Id>,
    #[serde(default)]
    pub output_artifact_id: Option<Id>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub started_at: Option<i64>,
    #[serde(default)]
    pub finished_at: Option<i64>,
}

fn default_max_attempts() -> u32 {
    2
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Artifact {
    pub id: Id,
    pub project_id: Id,
    pub task_id: Id,
    pub bot_id: Id,
    pub kind: String,
    pub path: String,
    pub bytes: u64,
    #[serde(default)]
    pub preview: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectEvent {
    pub id: Id,
    pub project_id: Id,
    pub ts: i64,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub task_id: Option<Id>,
    #[serde(default)]
    pub bot_id: Option<Id>,
    #[serde(default)]
    pub text: Option<String>,
}
