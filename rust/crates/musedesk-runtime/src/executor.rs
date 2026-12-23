//! Graph executor: drives `musedesk_core::graph::reduce_graph` against real work.
//!
//! The reducer is pure and returns `Command`s; this module executes them:
//! - `EmitEvent`  -> appended to `projects/<id>/events.jsonl`
//! - `Notify`     -> collected in `Executor::notifications`
//! - `AwaitHuman` -> nothing to do (state is already `WaitingHuman`)
//! - `RunNode`    -> cache lookup -> `NodeCached`; otherwise `NodeRunner::run` -> `NodeCompleted`
//!   or `NodeFailed` (the reducer decides retry vs. fail and may queue follow-up commands)
//!
//! Pure node kinds (`InputText`, `InputFile`, `OutputFile`, `MergeConcat`, `MergeVote`,
//! `MergeJudge`, `BranchIf`, `Transform`, `LoopMap`, `TriggerSchedule`) are evaluated here
//! without a runner; `BotChat` builds the layered prompt via `assemble_prompt` and hands it to
//! the runner, then parses the `## ARTIFACT` contract from the reply. `BotPool` fans the task out
//! to every configured bot — one `BotChat` dispatch per bot, sequentially — and emits the
//! collected candidates as JSON for a merge node. `MergeJudge` with `config.judgeBotId`
//! dispatches that judge bot over the candidates; `Subgraph` runs the referenced project in a
//! fresh nested executor and forwards its sink output.
//!
//! Everything is synchronous: the Tauri shell runs `Executor` inside `spawn_blocking` and
//! implements `NodeRunner` with a blocking bridge over `eval_with_callback`.

use crate::projects::role_salt;
use crate::video::{
    compose_args, mp4_dimensions, ref_images_from, run_child_with_timeout, ChildError,
    ChildOutcome, ComposeConfig, VideoAction, VideoConfig, VideoError, VideoReply, VideoStatus,
    VideoSubmit, VideoTask, VideoTaskStore, MAX_BUSY_BACKOFF_MS,
};
use musedesk_core::contract::{parse_output_contract, OutputContract};
use musedesk_core::domain::{Bot, BotRole, Id, NodeKind, Project, ProjectEvent, ProjectStatus};
use musedesk_core::graph::{reduce_graph, Command, GraphInput, GraphState};
use musedesk_core::prompt::{assemble_prompt, truncate_chars, PromptCtx, MAX_ARTIFACT_CHARS};
use musedesk_core::store::{atomic_write, Store};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn input_now(input: &GraphInput) -> i64 {
    match input {
        GraphInput::Start { now }
        | GraphInput::Pause { now }
        | GraphInput::Cancel { now }
        | GraphInput::Resume { now }
        | GraphInput::Tick { now }
        | GraphInput::NodeCompleted { now, .. }
        | GraphInput::NodeCached { now, .. }
        | GraphInput::NodeFailed { now, .. }
        | GraphInput::HumanDecision { now, .. }
        | GraphInput::Fanout { now, .. } => *now,
    }
}

/// One `RunNode` command, enriched with the bot + assembled prompt for `BotChat` nodes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeRequest {
    pub project_id: Id,
    pub node_id: Id,
    pub kind: NodeKind,
    pub title: String,
    pub config: Value,
    pub inputs: BTreeMap<String, Value>,
    pub attempt: u32,
    /// `BotChat` only — the bot bound to this node and its account.
    pub bot_id: Option<Id>,
    pub account_id: Option<Id>,
    /// `BotChat` only — the fully assembled prompt to send into a fresh chat.
    pub prompt: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct NodeOutput {
    /// Value emitted on the node's output ports (object keyed by port name).
    pub value: Value,
    /// Raw reply text (`BotChat`): written as the node artifact and parsed for the contract.
    pub raw: Option<String>,
    /// Pre-parsed contract; when `None` the executor parses `raw`.
    pub contract: Option<OutputContract>,
}

impl NodeOutput {
    pub fn value(v: Value) -> Self {
        Self {
            value: v,
            raw: None,
            contract: None,
        }
    }

    pub fn reply(text: impl Into<String>) -> Self {
        Self {
            value: Value::Null,
            raw: Some(text.into()),
            contract: None,
        }
    }
}

/// Executes one node. The shell implements this against an account webview; tests use a fake.
pub trait NodeRunner {
    fn run(&self, req: &NodeRequest) -> Result<NodeOutput, String>;

    /// P8.36: one atomic video driver action (`submit` / `poll` / `download` / `cancel`). The
    /// shell runs it against the account webview; tests script a mock. The default is a config
    /// error, so runners that never touch video keep compiling unchanged.
    fn video(&self, _action: &VideoAction) -> Result<VideoReply, VideoError> {
        Err(VideoError::Config(
            "video driver not wired in this runner".into(),
        ))
    }
}

/// A node failure plus whether the reducer should spend a retry dispatch on it (R3).
struct NodeFail {
    msg: String,
    retryable: bool,
}

impl NodeFail {
    /// Transient failure (runner error, empty reply, I/O): retried up to `max_attempts`.
    fn retryable(msg: impl Into<String>) -> Self {
        Self {
            msg: msg.into(),
            retryable: true,
        }
    }

    /// Deterministic failure (node config): a retry cannot change the outcome, so the node
    /// fails on the first attempt instead of burning a dispatch on it.
    fn config(msg: impl Into<String>) -> Self {
        Self {
            msg: msg.into(),
            retryable: false,
        }
    }
}

impl From<String> for NodeFail {
    fn from(msg: String) -> Self {
        Self::retryable(msg)
    }
}

pub struct Executor {
    store: Store,
    pub project: Project,
    pub state: GraphState,
    bots: Vec<Bot>,
    cache: BTreeMap<u64, Value>,
    /// `(level, message)` pairs emitted by the reducer.
    pub notifications: Vec<(String, String)>,
    now: i64,
    event_seq: u64,
    /// Subgraph nesting level (0 = top-level). A `Subgraph` node runs a fresh nested executor
    /// with `depth + 1`; at `MAX_SUBGRAPH_DEPTH` the node fails as a config error.
    depth: u32,
    /// `false` for a nested `Subgraph` executor: it evaluates the child graph in memory only and
    /// never touches the child project's `project.json` / `state.json` / `cache.json` /
    /// `events.jsonl` / `artifacts/`. A child project keeps whatever state its own run saved.
    persist: bool,
    /// Test seam (R6): total event appends attempted by this executor.
    event_writes: u32,
    /// Test seam (R6): 1-based index of the event append that fails once (`None` = no fault).
    event_fail_at: Option<u32>,
}

/// A `Subgraph` node may nest at most this many levels deep (A → B → C); a deeper or cyclic
/// reference fails as a deterministic config error instead of recursing forever.
const MAX_SUBGRAPH_DEPTH: u32 = 3;

/// `group_chat`: OpenMausBot allows 3 rework rounds and its app refuses a 4th rework of the same
/// request to the same checker — `maxReworks` is clamped to this ceiling.
const MAX_GROUP_REWORKS: u32 = 4;
/// `group_chat`: hard ceiling for `maxTurns` (every turn is one real dispatch).
const MAX_GROUP_TURNS: u32 = 24;

impl Executor {
    pub fn new(store: Store, project: Project, bots: Vec<Bot>) -> Self {
        let salt = role_salt(&bots);
        let state = Self::load_state(&store, &project, &salt)
            .unwrap_or_else(|| GraphState::new(&project.id, &project.graph, project.max_dispatches, &salt));
        let event_seq = store
            .read_events(&project.id)
            .map(|evs| evs.len() as u64)
            .unwrap_or(0);
        let cache = Self::load_cache(&store, &project.id);
        Self {
            store,
            project,
            state,
            bots,
            cache,
            notifications: Vec::new(),
            now: 0,
            event_seq,
            depth: 0,
            persist: true,
            event_writes: 0,
            event_fail_at: None,
        }
    }

    /// Fresh executor for a `Subgraph` node: no state / cache inherited from a previous
    /// invocation of the referenced project, `depth` incremented for the recursion guard, and
    /// `persist = false` so the child project's own files are left untouched.
    fn nested(store: Store, project: Project, bots: Vec<Bot>, depth: u32) -> Self {
        let salt = role_salt(&bots);
        let state = GraphState::new(&project.id, &project.graph, project.max_dispatches, &salt);
        let event_seq = store
            .read_events(&project.id)
            .map(|evs| evs.len() as u64)
            .unwrap_or(0);
        Self {
            store,
            project,
            state,
            bots,
            cache: BTreeMap::new(),
            notifications: Vec::new(),
            now: 0,
            event_seq,
            depth,
            persist: false,
            event_writes: 0,
            event_fail_at: None,
        }
    }

    /// Test seam (R6): fail the `n`-th event append from now (1-based) once with
    /// `"injected event write failure"`, then behave normally. Used to pin what a mid-loop
    /// event-write failure does to a `bot_pool` (whole pool retried, `Fanout` re-charged).
    #[doc(hidden)]
    pub fn fail_event_write_at(&mut self, n: u32) {
        self.event_writes = 0;
        self.event_fail_at = Some(n);
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn cache_path(&self) -> PathBuf {
        self.store.project_dir(&self.project.id).join("cache.json")
    }

    pub fn state_path(&self) -> PathBuf {
        self.store.project_dir(&self.project.id).join("state.json")
    }

    /// Reloads the persisted graph state so a project can be resumed across executor instances
    /// (the Tauri shell builds a fresh `Executor` per command). Returns `None` when the saved
    /// state does not match the current graph / role salt, in which case a fresh state is used.
    fn load_state(store: &Store, project: &Project, salt: &str) -> Option<GraphState> {
        let text = std::fs::read_to_string(store.project_dir(&project.id).join("state.json")).ok()?;
        let mut st: GraphState = serde_json::from_str(&text).ok()?;
        if st.project_id != project.id || st.role_salt != salt {
            return None;
        }
        if st.runs.len() != project.graph.nodes.len()
            || !project.graph.nodes.iter().all(|n| st.runs.contains_key(&n.id))
        {
            return None;
        }
        // R5: an edited project budget (`project.max_dispatches != budget_window`) starts a new
        // window — adopt it, never dropping the cap below what was already dispatched. When the
        // project budget is unchanged, keep a cap that a `Resume` after exhaustion has extended
        // (shrinking it back would bring the deadlock back on the next command).
        if st.budget_window != project.max_dispatches {
            let old_window = st.budget_window;
            st.budget_window = project.max_dispatches;
            st.max_dispatches = if project.max_dispatches > old_window {
                // R5b: raising the budget never shrinks the cap — a cap a `Resume` already
                // extended (window 3, cap 8 after a resume at 5) keeps its headroom; the clamp
                // at `dispatches` keeps the cap above an overrun the project already made
                st.max_dispatches
                    .max(project.max_dispatches)
                    .max(st.dispatches)
            } else {
                // lowering the budget adopts the smaller cap, never below what was dispatched
                st.dispatches.max(project.max_dispatches)
            };
        } else {
            st.max_dispatches = project.max_dispatches.max(st.max_dispatches);
        }
        Some(st)
    }

    fn save_state(&self) {
        if let Ok(text) = serde_json::to_string_pretty(&self.state) {
            let _ = atomic_write(&self.state_path(), text.as_bytes());
        }
    }

    fn load_cache(store: &Store, project_id: &str) -> BTreeMap<u64, Value> {
        let path = store.project_dir(project_id).join("cache.json");
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn save_cache(&self) {
        if let Ok(text) = serde_json::to_string_pretty(&self.cache) {
            let _ = atomic_write(&self.cache_path(), text.as_bytes());
        }
    }

    pub fn cached(&self, key: u64) -> Option<&Value> {
        self.cache.get(&key)
    }

    // -- inputs -------------------------------------------------------------

    pub fn start<R: NodeRunner>(&mut self, now: i64, runner: &R) -> Result<(), String> {
        self.advance(GraphInput::Start { now }, runner)
    }

    pub fn pause<R: NodeRunner>(&mut self, now: i64, runner: &R) -> Result<(), String> {
        self.advance(GraphInput::Pause { now }, runner)
    }

    pub fn resume<R: NodeRunner>(&mut self, now: i64, runner: &R) -> Result<(), String> {
        self.advance(GraphInput::Resume { now }, runner)
    }

    /// Stops the run (`GraphInput::Cancel`): every node that has not settled becomes
    /// `Cancelled`, the project status becomes `cancelled`, and the cancel flag is cleared.
    /// Idempotent; a `completed` / `failed` project is left as it is.
    pub fn cancel<R: NodeRunner>(&mut self, now: i64, runner: &R) -> Result<(), String> {
        let _ = self.store.clear_cancel(&self.project.id);
        self.advance(GraphInput::Cancel { now }, runner)
    }

    pub fn human_decision<R: NodeRunner>(
        &mut self,
        node_id: &str,
        approve: bool,
        note: Option<String>,
        now: i64,
        runner: &R,
    ) -> Result<(), String> {
        self.advance(
            GraphInput::HumanDecision {
                node_id: node_id.to_string(),
                approve,
                note,
                now,
            },
            runner,
        )
    }

    pub fn advance<R: NodeRunner>(&mut self, input: GraphInput, runner: &R) -> Result<(), String> {
        self.now = input_now(&input);
        let (state, cmds) = reduce_graph(&self.project.graph, &self.state, &input);
        self.state = state;
        self.chain(cmds, runner)?;
        self.sync_project();
        if self.persist {
            // a cancel request that arrived after the last checkpoint is dropped here: `chain`
            // has no dispatches left, and a leftover flag would cancel the *next* run of this
            // project (e.g. after a graph edit cleared `state.json`)
            let _ = self.store.clear_cancel(&self.project.id);
            self.store
                .save_project(&self.project)
                .map_err(|e| e.to_string())?;
            self.save_state();
            self.save_cache();
        }
        Ok(())
    }

    /// Cooperative cancellation. `project_cancel` (another command, another `Executor`) drops
    /// `cancel.flag` into the project dir; the first checkpoint that sees it applies
    /// `GraphInput::Cancel` to *this* executor's state, records the emitted events and clears the
    /// flag. Returns `true` once the run is cancelled (the caller stops dispatching).
    ///
    /// A nested (`persist = false`) executor never touches the child project's flag: the child's
    /// own cancel request belongs to the child's own run.
    fn poll_cancel(&mut self) -> bool {
        if self.state.cancelled {
            return true;
        }
        if !self.persist || !self.store.cancel_requested(&self.project.id) {
            return false;
        }
        let _ = self.store.clear_cancel(&self.project.id);
        let (st, cmds) = reduce_graph(
            &self.project.graph,
            &self.state,
            &GraphInput::Cancel { now: self.now },
        );
        self.state = st;
        for cmd in cmds {
            match cmd {
                Command::EmitEvent { kind, node_id, text } => {
                    let _ = self.record_event(&kind, node_id, text);
                }
                Command::Notify { level, message } => self.notifications.push((level, message)),
                _ => {}
            }
        }
        true
    }

    // -- command execution --------------------------------------------------

    /// Runs one node and feeds its outcome back into the reducer. Follow-up commands produced by
    /// that reduce call (retries, newly-ready nodes) are executed depth-first before returning.
    fn run_node<R: NodeRunner>(
        &mut self,
        node_id: &str,
        kind: NodeKind,
        inputs: &BTreeMap<String, Value>,
        cache_key: u64,
        attempt: u32,
        runner: &R,
    ) -> Result<(), String> {
        // 1. cache hit -> NodeCached, runner is not called
        if let Some(cached) = self.cache.get(&cache_key).cloned() {
            self.record_event("node.cache_hit", Some(node_id.to_string()), None)?;
            let (st, follow) = reduce_graph(
                &self.project.graph,
                &self.state,
                &GraphInput::NodeCached {
                    node_id: node_id.to_string(),
                    output: cached,
                    now: self.now,
                },
            );
            self.state = st;
            return self.chain(follow, runner);
        }

        // 2. execute: pure kinds compute locally, BotPool fans out, MergeJudge with a judge bot
        // dispatches that bot, Subgraph runs a nested project, everything else is a runner call
        let outcome: Result<Value, NodeFail> = match kind {
            NodeKind::InputText
            | NodeKind::OutputFile
            | NodeKind::MergeConcat
            | NodeKind::MergeVote
            | NodeKind::BranchIf
            | NodeKind::Transform
            | NodeKind::InputFile
            | NodeKind::LoopMap
            | NodeKind::TriggerSchedule => self.run_pure(node_id, kind, inputs, attempt),
            NodeKind::MergeJudge => {
                if self.judge_bot_id(node_id).is_some() {
                    self.run_judge(node_id, inputs, attempt, runner)
                } else {
                    self.run_pure(node_id, kind, inputs, attempt)
                }
            }
            NodeKind::BotPool => self.run_pool(node_id, inputs, attempt, runner),
            NodeKind::GroupChat => self.run_group_chat(node_id, inputs, attempt, runner),
            NodeKind::VideoGenerate => self.run_video(node_id, inputs, attempt, runner),
            NodeKind::VideoCompose => self.run_compose(node_id, inputs, attempt),
            NodeKind::Subgraph => self.run_subgraph(node_id, inputs, attempt, runner),
            _ => match self.build_request(node_id, kind, inputs, attempt) {
                Ok(req) => runner
                    .run(&req)
                    .map_err(NodeFail::retryable)
                    .and_then(|out| {
                        self.finalize_output(node_id, kind, attempt, out)
                            .map_err(NodeFail::retryable)
                    }),
                Err(e) => Err(e),
            },
        };

        // a cancel that landed while the node was running (checked inside `run_pool` /
        // `run_subgraph`) already marked it `Cancelled` in `self.state` — drop the partial
        // outcome instead of feeding it back to the reducer
        if self.state.cancelled {
            return Ok(());
        }

        let (st, follow) = match outcome {
            Ok(value) => {
                // F1: a partially failed pool is a degraded result — caching it would keep the
                // missing worker missing on every rerun (same cache key, no way to retry it)
                if cacheable(kind, &value) {
                    self.cache.insert(cache_key, value.clone());
                }
                reduce_graph(
                    &self.project.graph,
                    &self.state,
                    &GraphInput::NodeCompleted {
                        node_id: node_id.to_string(),
                        output: value,
                        now: self.now,
                    },
                )
            }
            Err(err) => reduce_graph(
                &self.project.graph,
                &self.state,
                &GraphInput::NodeFailed {
                    node_id: node_id.to_string(),
                    error: err.msg,
                    retryable: err.retryable,
                    now: self.now,
                },
            ),
        };
        self.state = st;
        self.chain(follow, runner)
    }

    /// Executes commands produced by a reduce call (retries, newly-ready nodes) depth-first.
    fn chain<R: NodeRunner>(&mut self, cmds: Vec<Command>, runner: &R) -> Result<(), String> {
        if cmds.is_empty() {
            return Ok(());
        }
        let mut queue: VecDeque<Command> = cmds.into_iter().collect();
        while let Some(cmd) = queue.pop_front() {
            match cmd {
                Command::EmitEvent { kind, node_id, text } => {
                    self.record_event(&kind, node_id, text)?;
                }
                Command::Notify { level, message } => {
                    self.notifications.push((level, message));
                }
                Command::AwaitHuman { .. } => {}
                Command::RunNode {
                    node_id,
                    kind,
                    inputs,
                    cache_key,
                    attempt,
                } => {
                    // cancel checkpoint: stop right before dispatching new work (events for work
                    // that already finished are recorded first, so the log stays truthful)
                    if self.poll_cancel() {
                        return Ok(());
                    }
                    // depth-first: nested reduce results are chained inside run_node
                    self.run_node(&node_id, kind, &inputs, cache_key, attempt, runner)?;
                    // the node itself cancelled the run (a `bot_pool` stop): the rest of this
                    // queue (already-enqueued `node.dispatched` events, sibling `RunNode`s)
                    // belongs to work that will never run — drop it instead of logging dispatches
                    // after `project.cancelled`
                    if self.state.cancelled {
                        return Ok(());
                    }
                }
            }
        }
        Ok(())
    }

    fn run_pure(
        &mut self,
        node_id: &str,
        kind: NodeKind,
        inputs: &BTreeMap<String, Value>,
        attempt: u32,
    ) -> Result<Value, NodeFail> {
        let node = self
            .project
            .graph
            .nodes
            .iter()
            .find(|n| n.id == node_id)
            .ok_or_else(|| NodeFail::config(format!("unknown node: {node_id}")))?;
        match kind {
            NodeKind::InputText => {
                let configured = node
                    .config
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let text = if configured.trim().is_empty() {
                    self.project.brief.clone()
                } else {
                    configured
                };
                Ok(json!({ "out": text }))
            }
            NodeKind::OutputFile => {
                let content = inputs.get("content").cloned().unwrap_or(Value::Null);
                let text = match &content {
                    Value::String(s) => s.clone(),
                    Value::Null => String::new(),
                    other => other.to_string(),
                };
                if self.persist && !text.trim().is_empty() {
                    let path = self
                        .store
                        .write_artifact(&self.project.id, node_id, attempt, &text)
                        .map_err(|e| e.to_string())?;
                    self.record_event(
                        "node.artifact",
                        Some(node_id.to_string()),
                        Some(path.to_string_lossy().to_string()),
                    )?;
                }
                Ok(json!({}))
            }
            NodeKind::MergeConcat => {
                let picked = candidate_texts(inputs.get("candidates"));
                if picked.is_empty() {
                    return Err(NodeFail::config(format!(
                        "merge_concat: no usable candidates ({} received, all failed or empty)",
                        candidate_count(inputs.get("candidates"))
                    )));
                }
                let joined = picked
                    .iter()
                    .map(|(_, t)| t.as_str())
                    .collect::<Vec<_>>()
                    .join("\n\n");
                Ok(json!({ "out": joined, "count": picked.len() }))
            }
            NodeKind::MergeVote => {
                let picked = candidate_texts(inputs.get("candidates"));
                if picked.is_empty() {
                    return Err(NodeFail::config(format!(
                        "merge_vote: no usable candidates ({} received, all failed or empty)",
                        candidate_count(inputs.get("candidates"))
                    )));
                }
                // tally by normalised text (case / width / whitespace / punctuation insensitive);
                // first-seen order decides ties, and the first-seen spelling is what gets shown
                let mut tally: Vec<(String, String, u32)> = Vec::new();
                for (_, text) in &picked {
                    let key = normalize_vote(text);
                    match tally.iter_mut().find(|(k, _, _)| *k == key) {
                        Some((_, _, n)) => *n += 1,
                        None => tally.push((key, text.trim().to_string(), 1)),
                    }
                }
                let mut best = (tally[0].1.clone(), tally[0].2);
                for (_, rep, n) in &tally {
                    if *n > best.1 {
                        best = (rep.clone(), *n);
                    }
                }
                Ok(json!({
                    "out": {
                        "winner": best.0,
                        "count": best.1,
                        "total": picked.len(),
                        "tally": tally
                            .iter()
                            .map(|(k, t, n)| json!({ "text": t, "key": k, "count": n }))
                            .collect::<Vec<_>>(),
                    }
                }))
            }
            NodeKind::MergeJudge => {
                let picked = candidate_texts(inputs.get("candidates"));
                if picked.is_empty() {
                    return Err(NodeFail::config(format!(
                        "merge_judge: no usable candidates ({} received, all failed or empty)",
                        candidate_count(inputs.get("candidates"))
                    )));
                }
                // R2: a port value only wins if it actually yields text; an object without
                // `out`/`text` (or with an empty one) falls back to `config.criteria` instead of
                // silently scoring every candidate 0.
                let criteria = self.judge_criteria(node, inputs);
                let keys = split_keywords(&criteria);
                // deterministic scoring: how many criteria keywords each reply mentions
                let scored: Vec<(String, String, usize)> = picked
                    .iter()
                    .map(|(bot, text)| {
                        let lower = text.to_lowercase();
                        let hits = keys.iter().filter(|k| lower.contains(k.as_str())).count();
                        (bot.clone(), text.clone(), hits)
                    })
                    .collect();
                let mut best_idx = 0usize;
                for i in 1..scored.len() {
                    if scored[i].2 > scored[best_idx].2 {
                        best_idx = i;
                    }
                }
                Ok(json!({
                    "out": scored[best_idx].1,
                    "score": scored[best_idx].2,
                    "keywords": keys,
                    "scores": scored
                        .iter()
                        .map(|(b, _, s)| json!({ "botId": b, "score": s }))
                        .collect::<Vec<_>>(),
                }))
            }
            NodeKind::BranchIf => {
                let raw = inputs.get("in").map(value_to_text).unwrap_or_default();
                let field = node
                    .config
                    .get("field")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let equals = node
                    .config
                    .get("equals")
                    .map(value_to_text)
                    .unwrap_or_default();
                let actual = if field.is_empty() {
                    raw.trim().to_string()
                } else {
                    // `field` reads a key out of the JSON input; a dotted path walks nested
                    // objects (`data.verdict`); non-JSON input yields ""
                    serde_json::from_str::<Value>(&raw)
                        .ok()
                        .and_then(|v| lookup_field(&v, &field).cloned())
                        .map(|v| value_to_text(&v).trim().to_string())
                        .unwrap_or_default()
                };
                let taken = if equals.trim().is_empty() {
                    !actual.is_empty() && actual != "false" && actual != "0" && actual != "null"
                } else {
                    actual == equals.trim()
                };
                // only the taken port is present: the untaken branch is Skipped downstream
                Ok(if taken {
                    json!({ "true": raw })
                } else {
                    json!({ "false": raw })
                })
            }
            NodeKind::Transform => {
                let raw = inputs.get("in").map(value_to_text).unwrap_or_default();
                let template = node
                    .config
                    .get("template")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if template.trim().is_empty() {
                    let parsed = serde_json::from_str::<Value>(&raw)
                        .unwrap_or_else(|_| json!({ "text": raw }));
                    return Ok(json!({ "out": parsed }));
                }
                // P7: `{{in}}` stays the raw substitution (numbers / JSON fragments in value
                // position); `{{in_str}}` escapes the input for a JSON string literal and
                // `{{in_json}}` embeds it as one JSON value (parsed JSON, else a quoted string)
                let in_str = {
                    let quoted = serde_json::to_string(&raw).unwrap_or_else(|_| "\"\"".into());
                    quoted[1..quoted.len().saturating_sub(1)].to_string()
                };
                let in_json = match serde_json::from_str::<Value>(raw.trim()) {
                    Ok(v) => v.to_string(),
                    Err(_) => serde_json::to_string(&raw).unwrap_or_else(|_| "\"\"".into()),
                };
                let filled = fill_template(
                    template,
                    &[
                        ("{{in_json}}", &in_json),
                        ("{{in_str}}", &in_str),
                        ("{{in}}", &raw),
                    ],
                );
                let parsed: Value = serde_json::from_str(&filled).map_err(|e| {
                    NodeFail::config(format!(
                        "transform: template is not valid JSON after substitution: {e}"
                    ))
                })?;
                Ok(json!({ "out": parsed }))
            }
            NodeKind::InputFile => {
                let rel = node
                    .config
                    .get("path")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if rel.is_empty() {
                    return Err(NodeFail::config(format!(
                        "input_file {node_id}: config.path is required"
                    )));
                }
                let path = self
                    .resolve_project_path(&rel)
                    .map_err(|e| NodeFail::config(format!("input_file {node_id}: {e}")))?;
                // an I/O failure stays retryable (the file may be written by another process)
                let text = std::fs::read_to_string(&path).map_err(|e| {
                    NodeFail::retryable(format!("input_file {node_id}: cannot read {rel}: {e}"))
                })?;
                Ok(json!({ "out": text, "path": rel, "bytes": text.len() }))
            }
            NodeKind::LoopMap => {
                let items: Vec<Value> = match inputs.get("list") {
                    Some(Value::Array(a)) => a.clone(),
                    Some(Value::String(s)) => match serde_json::from_str::<Value>(s.trim()) {
                        Ok(Value::Array(a)) => a,
                        _ => {
                            return Err(NodeFail::config(format!(
                                "loop_map {node_id}: list input must be a JSON array"
                            )))
                        }
                    },
                    Some(Value::Null) | None => Vec::new(),
                    Some(other) => {
                        return Err(NodeFail::config(format!(
                            "loop_map {node_id}: list input must be a JSON array, got {other}"
                        )))
                    }
                };
                let max_items = node
                    .config
                    .get("maxItems")
                    .and_then(Value::as_u64)
                    .unwrap_or(10)
                    .max(1) as usize;
                let port_tpl = inputs.get("template").map(value_to_text).unwrap_or_default();
                let template = if !port_tpl.trim().is_empty() {
                    port_tpl
                } else {
                    node.config
                        .get("template")
                        .and_then(Value::as_str)
                        .unwrap_or("{{item}}")
                        .to_string()
                };
                let truncated = items.len() > max_items;
                let out: Vec<String> = items
                    .iter()
                    .take(max_items)
                    .enumerate()
                    .map(|(i, item)| {
                        let text = match item {
                            Value::String(s) => s.clone(),
                            other => other.to_string(),
                        };
                        let item_json = match item {
                            Value::String(s) => serde_json::to_string(s).unwrap_or_default(),
                            other => other.to_string(),
                        };
                        let idx = i.to_string();
                        fill_template(
                            &template,
                            &[("{{item_json}}", &item_json), ("{{item}}", &text), ("{{index}}", &idx)],
                        )
                    })
                    .collect();
                Ok(json!({ "out": out, "count": out.len(), "truncated": truncated }))
            }
            NodeKind::TriggerSchedule => {
                let cron = node
                    .config
                    .get("cron")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                // there is no scheduler daemon in the executor: the node fires when the graph is
                // driven (`start` / `resume`) and emits the trigger timestamp for downstream nodes
                Ok(json!({ "out": self.now.to_string(), "firedAt": self.now, "cron": cron }))
            }
            other => Err(NodeFail::config(format!(
                "node kind not handled by run_pure: {other:?}"
            ))),
        }
    }

    /// `config.path` of an `input_file` node: relative to the project directory, no absolute
    /// path, no `..` / prefix component — a graph cannot read outside its own project dir.
    fn resolve_project_path(&self, rel: &str) -> Result<PathBuf, String> {
        use std::path::Component;
        let p = std::path::Path::new(rel);
        if p.is_absolute() {
            return Err(format!("path {rel} must be relative to the project directory"));
        }
        for comp in p.components() {
            match comp {
                Component::Normal(_) | Component::CurDir => {}
                _ => return Err(format!("path {rel} must stay inside the project directory")),
            }
        }
        Ok(self.store.project_dir(&self.project.id).join(p))
    }

    /// The judge bot configured on a `merge_judge` node (`config.judgeBotId` / `judge_bot_id`),
    /// if any — when present the node dispatches that bot instead of keyword scoring.
    fn judge_bot_id(&self, node_id: &str) -> Option<String> {
        let node = self.project.graph.nodes.iter().find(|n| n.id == node_id)?;
        node.config
            .get("judgeBotId")
            .or_else(|| node.config.get("judge_bot_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    }

    /// `merge_judge` criteria: a non-empty `criteria` port string wins, an object contributes
    /// its `out` field falling through to `text` (each filtered on non-blank text), otherwise
    /// `config.criteria`. Shared by keyword scoring and the judge-bot path.
    fn judge_criteria(&self, node: &musedesk_core::domain::Node, inputs: &BTreeMap<String, Value>) -> String {
        let from_port: Option<String> = match inputs.get("criteria") {
            Some(Value::String(s)) if !s.trim().is_empty() => Some(s.clone()),
            Some(Value::Object(o)) => {
                // R9: `out: null` / `out: ""` falls through to `text`
                let pick = |k: &str| o.get(k).map(value_to_text).filter(|s| !s.trim().is_empty());
                pick("out").or_else(|| pick("text"))
            }
            _ => None,
        };
        from_port.unwrap_or_else(|| {
            node.config
                .get("criteria")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        })
    }

    /// `merge_judge` with `config.judgeBotId`: dispatches the judge bot over the candidates
    /// (task = criteria + numbered candidates) and uses its reply — a 1-based candidate number —
    /// as the winner. A missing / unknown / disabled judge bot is a config error (no retry); a
    /// judge reply without a usable number is retryable.
    fn run_judge<R: NodeRunner>(
        &mut self,
        node_id: &str,
        inputs: &BTreeMap<String, Value>,
        attempt: u32,
        runner: &R,
    ) -> Result<Value, NodeFail> {
        let node = self
            .project
            .graph
            .nodes
            .iter()
            .find(|n| n.id == node_id)
            .cloned()
            .ok_or_else(|| NodeFail::config(format!("unknown node: {node_id}")))?;
        let bid = self.judge_bot_id(node_id).unwrap_or_default();
        let bot = self
            .bots
            .iter()
            .find(|b| b.id == bid)
            .cloned()
            .ok_or_else(|| NodeFail::config(format!("merge_judge {node_id}: unknown judge bot {bid}")))?;
        if !bot.enabled {
            return Err(NodeFail::config(format!(
                "merge_judge {node_id}: judge bot {bid} is disabled"
            )));
        }
        let picked = candidate_texts(inputs.get("candidates"));
        if picked.is_empty() {
            return Err(NodeFail::config(format!(
                "merge_judge {node_id}: no usable candidates ({} received, all failed or empty)",
                candidate_count(inputs.get("candidates"))
            )));
        }
        let criteria = self.judge_criteria(&node, inputs);
        let keys = split_keywords(&criteria);
        let mut task = String::from("你是评审。根据下面的评审标准，从候选中选出最好的一份。\n");
        if !criteria.trim().is_empty() {
            task.push_str(&format!("评审标准：{}\n", criteria.trim()));
        }
        task.push_str("候选：\n");
        for (i, (b, text)) in picked.iter().enumerate() {
            let who = if b.is_empty() { "-" } else { b.as_str() };
            task.push_str(&format!("{}. [{}] {}\n", i + 1, who, text));
        }
        task.push_str(&format!(
            "只回复入选候选的编号（1 到 {} 之间的一个整数），不要解释。",
            picked.len()
        ));
        let mut judge_inputs: BTreeMap<String, Value> = BTreeMap::new();
        judge_inputs.insert("task".into(), Value::String(task));
        let req = self.chat_request_for(node_id, &node.title, &node.config, &judge_inputs, attempt, &bot);
        let out = runner.run(&req).map_err(NodeFail::retryable)?;
        let value = self
            .finalize_reply(node_id, None, attempt, out)
            .map_err(NodeFail::retryable)?;
        let body = value.get("out").and_then(Value::as_str).unwrap_or("").to_string();
        let choice = parse_choice(&body, picked.len()).ok_or_else(|| {
            NodeFail::retryable(format!(
                "merge_judge {node_id}: judge bot {bid} did not name a candidate number (1..={}): {:?}",
                picked.len(),
                body.chars().take(120).collect::<String>()
            ))
        })?;
        let idx = choice - 1;
        let scores: Vec<Value> = picked
            .iter()
            .enumerate()
            .map(|(i, (b, text))| {
                let lower = text.to_lowercase();
                let hits = keys.iter().filter(|k| lower.contains(k.as_str())).count();
                json!({ "botId": b, "score": hits, "choice": i + 1 })
            })
            .collect();
        Ok(json!({
            "out": picked[idx].1,
            "choice": choice,
            "judge": bot.id,
            "score": scores[idx]["score"],
            "keywords": keys,
            "scores": scores,
        }))
    }

    /// `Subgraph`: runs the referenced project's graph in a fresh nested executor (fresh state
    /// and cache, depth + 1) and forwards its sink output on `out`. The child's dispatches are
    /// charged to the parent's budget via `Fanout` (the parent already paid 1 for this node).
    fn run_subgraph<R: NodeRunner>(
        &mut self,
        node_id: &str,
        _inputs: &BTreeMap<String, Value>,
        _attempt: u32,
        runner: &R,
    ) -> Result<Value, NodeFail> {
        let node = self
            .project
            .graph
            .nodes
            .iter()
            .find(|n| n.id == node_id)
            .cloned()
            .ok_or_else(|| NodeFail::config(format!("unknown node: {node_id}")))?;
        let pid = node
            .config
            .get("projectId")
            .or_else(|| node.config.get("project_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| NodeFail::config(format!("subgraph {node_id}: config.projectId is required")))?
            .to_string();
        if pid == self.project.id {
            return Err(NodeFail::config(format!(
                "subgraph {node_id}: project {pid} cannot reference itself"
            )));
        }
        if self.depth >= MAX_SUBGRAPH_DEPTH {
            return Err(NodeFail::config(format!(
                "subgraph {node_id}: nesting deeper than {MAX_SUBGRAPH_DEPTH} levels (project {pid})"
            )));
        }
        let child_project = self.store.load_project(&pid).map_err(|e| {
            NodeFail::config(format!("subgraph {node_id}: cannot load project {pid}: {e}"))
        })?;
        let mut child = Executor::nested(self.store.clone(), child_project, self.bots.clone(), self.depth + 1);
        child.start(self.now, runner).map_err(NodeFail::retryable)?;
        // the child ran in memory only (`persist = false`): record one line on the *parent* log
        // so the subgraph invocation is still traceable without touching the child's files
        self.record_event(
            "node.subgraph",
            Some(node_id.to_string()),
            Some(format!(
                "project {pid}: {} dispatch(es), completed={} failed={} cancelled={}",
                child.state.dispatches,
                child.state.completed,
                child.state.failed,
                child.state.cancelled
            )),
        )
        .map_err(NodeFail::retryable)?;
        if child.state.dispatches > 0 {
            let (st, _) = reduce_graph(
                &self.project.graph,
                &self.state,
                &GraphInput::Fanout {
                    node_id: node_id.to_string(),
                    extra: child.state.dispatches,
                    now: self.now,
                },
            );
            self.state = st;
        }
        if child.state.failed {
            return Err(NodeFail::retryable(format!(
                "subgraph {node_id}: project {pid} failed ({} dispatch(es))",
                child.state.dispatches
            )));
        }
        if child.state.cancelled {
            return Err(NodeFail::config(format!(
                "subgraph {node_id}: project {pid} was cancelled ({} dispatch(es))",
                child.state.dispatches
            )));
        }
        if !child.state.completed {
            return Err(NodeFail::config(format!(
                "subgraph {node_id}: project {pid} did not complete (paused / waiting for a human decision)"
            )));
        }
        // sink outputs: one sink -> its `out` port value; several -> { sinkId: out }
        let sinks: Vec<String> = child
            .project
            .graph
            .nodes
            .iter()
            .filter(|n| !child.project.graph.edges.iter().any(|e| e.from.node == n.id))
            .map(|n| n.id.clone())
            .collect();
        let sink_value = |id: &str| -> Value {
            let out = child
                .state
                .runs
                .get(id)
                .and_then(|r| r.output.clone())
                .unwrap_or(Value::Null);
            match out {
                Value::Object(ref m) if m.contains_key("out") => m.get("out").cloned().unwrap_or(Value::Null),
                other => other,
            }
        };
        let out = if sinks.len() == 1 {
            sink_value(&sinks[0])
        } else {
            let mut m = serde_json::Map::new();
            for s in &sinks {
                m.insert(s.clone(), sink_value(s));
            }
            Value::Object(m)
        };
        Ok(json!({ "out": out, "projectId": pid, "dispatches": child.state.dispatches }))
    }

    /// `BotPool`: fans the node's task out to every configured bot (one `BotChat` dispatch per
    /// bot) and collects `{ botId, name, status, text | error }` candidates for a merge node.
    ///
    /// Workers run **sequentially**: each dispatch activates a real account webview and takes
    /// focus, so overlapping them would fight over the stage and the reply DOM. The node fails
    /// only when every worker fails; partial failures stay in the candidates as `status=failed`
    /// and are skipped by the merge nodes.
    fn run_pool<R: NodeRunner>(
        &mut self,
        node_id: &str,
        inputs: &BTreeMap<String, Value>,
        attempt: u32,
        runner: &R,
    ) -> Result<Value, NodeFail> {
        let node = self
            .project
            .graph
            .nodes
            .iter()
            .find(|n| n.id == node_id)
            .cloned()
            .ok_or_else(|| NodeFail::config(format!("unknown node: {node_id}")))?;

        // F6: a wrong type is a config error, not "use the project members"
        let mut bot_ids: Vec<String> = match node.config.get("botIds").or_else(|| node.config.get("bot_ids")) {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(a)) => {
                let mut ids = Vec::with_capacity(a.len());
                for v in a {
                    match v.as_str() {
                        Some(s) => ids.push(s.to_string()),
                        None => {
                            return Err(NodeFail::config(format!(
                                "bot_pool {node_id}: config.botIds must contain only bot id strings, got {v}"
                            )))
                        }
                    }
                }
                ids
            }
            Some(other) => {
                return Err(NodeFail::config(format!(
                    "bot_pool {node_id}: config.botIds must be an array of bot ids, got {other}"
                )))
            }
        };
        if bot_ids.is_empty() {
            // no explicit roster -> fan out to the project members
            bot_ids = self.project.member_bot_ids.clone();
        }
        if bot_ids.is_empty() {
            return Err(NodeFail::config(format!(
                "bot_pool {node_id}: no bots configured (config.botIds is empty and the project has no members)"
            )));
        }
        let mut seen: BTreeSet<String> = BTreeSet::new();
        bot_ids.retain(|b| seen.insert(b.clone()));

        // F4: only known + enabled bots are actually dispatched, so only they are charged.
        // F5: charge *before* the loop so a mid-loop event failure cannot skip the accounting.
        let planned = bot_ids
            .iter()
            .filter(|bid| self.bots.iter().any(|b| b.id == **bid && b.enabled))
            .count();
        if planned == 0 {
            // R3: every configured id is unknown or disabled — a config error, not a transient
            // failure. Retrying would re-run the same roster and burn another dispatch.
            return Err(NodeFail::config(format!(
                "bot_pool {node_id}: no runnable worker ({} configured bot(s), all unknown or disabled)",
                bot_ids.len()
            )));
        }
        let extra = planned.saturating_sub(1) as u32;
        if extra > 0 {
            let (st, _) = reduce_graph(
                &self.project.graph,
                &self.state,
                &GraphInput::Fanout {
                    node_id: node_id.to_string(),
                    extra,
                    now: self.now,
                },
            );
            self.state = st;
        }

        let mut candidates: Vec<Value> = Vec::new();
        let mut ok = 0usize;
        let mut failed = 0usize;
        let mut errors: Vec<String> = Vec::new();

        for bid in &bot_ids {
            // cancel checkpoint: one worker is a full webview turn (minutes), so the roster is
            // stopped between workers instead of running every remaining bot first
            if self.poll_cancel() {
                return Err(NodeFail::config(format!(
                    "bot_pool {node_id}: cancelled by user"
                )));
            }
            let bot = self.bots.iter().find(|b| b.id == *bid).cloned();
            let bot_name = bot.as_ref().map(|b| b.name.clone()).unwrap_or_default();
            let outcome: Result<Value, String> = match bot {
                None => Err(format!("unknown bot {bid}")),
                Some(b) if !b.enabled => Err(format!("bot {bid} is disabled")),
                Some(b) => {
                    let req =
                        self.chat_request_for(node_id, &node.title, &node.config, inputs, attempt, &b);
                    match runner.run(&req) {
                        Ok(out) => self.finalize_reply(node_id, Some(bid), attempt, out),
                        Err(e) => Err(e),
                    }
                }
            };
            match outcome {
                Ok(value) => {
                    let body = value
                        .get("out")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let status = value
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    // F3: a reply that is only an `## ARTIFACT` block has an empty body; keep the
                    // raw text so a downstream merge is not handed an empty candidate
                    let text = if body.trim().is_empty() {
                        value
                            .get("raw")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim()
                            .to_string()
                    } else {
                        body
                    };
                    if text.trim().is_empty() {
                        // R1: neither a body nor a raw reply — an empty reply is a failed worker,
                        // not a `done` candidate with `text: ""` (that made `ok == N` while the
                        // merge then reported `no usable candidates`).
                        let err = "empty reply".to_string();
                        failed += 1;
                        errors.push(format!("{bid}: {err}"));
                        self.record_event_bot(
                            "node.pool_worker",
                            Some(node_id.to_string()),
                            Some(bid.clone()),
                            Some(format!("failed: {err}")),
                        )?;
                        candidates.push(json!({
                            "botId": bid,
                            "name": bot_name,
                            "status": "failed",
                            "error": err,
                            "text": "",
                        }));
                    } else {
                        ok += 1;
                        self.record_event_bot(
                            "node.pool_worker",
                            Some(node_id.to_string()),
                            Some(bid.clone()),
                            Some(format!("done (status={status}, {} chars)", text.chars().count())),
                        )?;
                        candidates.push(json!({
                            "botId": bid,
                            "name": bot_name,
                            "status": "done",
                            "contract": status,
                            "text": text,
                        }));
                    }
                }
                Err(err) => {
                    failed += 1;
                    errors.push(format!("{bid}: {err}"));
                    self.record_event_bot(
                        "node.pool_worker",
                        Some(node_id.to_string()),
                        Some(bid.clone()),
                        Some(format!("failed: {err}")),
                    )?;
                    candidates.push(json!({
                        "botId": bid,
                        "name": bot_name,
                        "status": "failed",
                        "error": err,
                        "text": "",
                    }));
                }
            }
        }

        // a cancel that landed during the last worker: the pool is done, the run is not
        if self.poll_cancel() {
            return Err(NodeFail::config(format!(
                "bot_pool {node_id}: cancelled by user"
            )));
        }
        if ok == 0 {
            return Err(NodeFail::retryable(format!(
                "bot_pool {node_id}: all {failed} worker(s) failed: {}",
                errors.join("; ")
            )));
        }
        Ok(json!({
            "out": candidates.clone(),
            "candidates": candidates,
            "ok": ok,
            "failed": failed,
        }))
    }

    /// `GroupChat` (P8.35): OpenMausBot's group chat mapped onto the graph. Members speak in
    /// turn over one shared transcript; the optional reviewer (`reviewerBotId`) checks each
    /// round and answers with a `VERDICT:` line — `PASS` ends the group, `REWORK | <reason>`
    /// starts another round from `reworkFrom` (at most `maxReworks`, hard ceiling 4). Routing:
    /// an `@member` mention in a reply always picks the next speaker, `mode: "lead"` lets the
    /// lead do the same with a `NEXT:` line, `mode: "auto"` asks `deciderBotId` (one extra
    /// dispatch, fails open to round-robin) and anything else keeps the round-robin order. A
    /// member can hand a side task to another bot with `DELEGATE: <bot> | <task>` — that bot
    /// runs on a fresh thread (no group transcript) and its reply lands back in the transcript.
    ///
    /// Every turn is one dispatch: the node's own dispatch pays for turn 1 and `Fanout` pays
    /// for each later turn (charged before the turn runs, so a mid-group failure cannot skip
    /// the accounting). `maxTurns` (default 12, ceiling 24) bounds the whole node.
    ///
    /// rev67w11 "simple group": `allBots: true` puts every enabled Bot in the room (the member
    /// list follows bots.json), and an empty `leadBotId` / `deciderBotId` / `reviewerBotId` /
    /// `reworkFrom` is filled from the members' Bot roles (lead → `lead`, judge → decider,
    /// reviewer → reviewer, rework restarts at the lead). Explicit config keys still win.
    fn run_group_chat<R: NodeRunner>(
        &mut self,
        node_id: &str,
        inputs: &BTreeMap<String, Value>,
        attempt: u32,
        runner: &R,
    ) -> Result<Value, NodeFail> {
        let node = self
            .project
            .graph
            .nodes
            .iter()
            .find(|n| n.id == node_id)
            .cloned()
            .ok_or_else(|| NodeFail::config(format!("unknown node: {node_id}")))?;
        let cfg = &node.config;

        // ---- members: deduped, unknown / disabled ones are reported in `skipped` ----
        // rev67w11: `allBots: true` = "every enabled Bot is in the room" — the member list
        // follows bots.json, so a Bot created later joins without touching the node config.
        let all_bots = cfg
            .get("allBots")
            .or_else(|| cfg.get("all_bots"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let raw_ids: Vec<String> = if all_bots {
            self.bots
                .iter()
                .filter(|b| b.enabled)
                .map(|b| b.id.clone())
                .collect()
        } else {
            match cfg.get("botIds").or_else(|| cfg.get("bot_ids")) {
                None | Some(Value::Null) => Vec::new(),
                Some(Value::Array(a)) => {
                    let mut ids = Vec::with_capacity(a.len());
                    for v in a {
                        match v.as_str() {
                            Some(s) => ids.push(s.to_string()),
                            None => {
                                return Err(NodeFail::config(format!(
                                    "group_chat {node_id}: config.botIds must contain only bot id strings, got {v}"
                                )))
                            }
                        }
                    }
                    ids
                }
                Some(other) => {
                    return Err(NodeFail::config(format!(
                        "group_chat {node_id}: config.botIds must be an array of bot ids, got {other}"
                    )))
                }
            }
        };
        if raw_ids.is_empty() {
            return Err(NodeFail::config(if all_bots {
                format!("group_chat {node_id}: allBots is on but there is no enabled bot")
            } else {
                format!("group_chat {node_id}: config.botIds is required (no members)")
            }));
        }
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut skipped: Vec<Value> = Vec::new();
        let mut member_ids: Vec<String> = Vec::new();
        for id in raw_ids.iter().filter(|id| seen.insert((*id).clone())) {
            match self.bots.iter().find(|b| &b.id == id) {
                Some(b) if b.enabled => member_ids.push(id.clone()),
                Some(_) => skipped.push(json!({ "botId": id, "reason": "disabled" })),
                None => skipped.push(json!({ "botId": id, "reason": "unknown" })),
            }
        }
        if member_ids.is_empty() {
            return Err(NodeFail::config(format!(
                "group_chat {node_id}: no runnable member ({} configured bot(s), all unknown or disabled)",
                raw_ids.len()
            )));
        }

        // ---- mode + named bots (all config errors are deterministic: no retry) ----
        let mode_raw = cfg
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_lowercase();
        let mode = if mode_raw.is_empty() {
            "round_robin".to_string()
        } else {
            mode_raw
        };
        if !matches!(mode.as_str(), "round_robin" | "lead" | "auto") {
            return Err(NodeFail::config(format!(
                "group_chat {node_id}: config.mode must be round_robin | lead | auto, got {mode:?}"
            )));
        }
        let opt_id = |keys: &[&str]| -> Option<String> {
            keys.iter()
                .find_map(|k| cfg.get(*k).and_then(Value::as_str))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        // rev67w11: role defaults. A member whose Bot role is lead / reviewer / judge is picked
        // automatically when the node config leaves the matching key empty — the group is
        // configured by giving each Bot its role instead of wiring five selects by hand.
        // Explicit keys always win (and are still validated against the member list).
        let member_with_role = |role: BotRole| -> Option<String> {
            member_ids
                .iter()
                .find(|id| {
                    self.bots
                        .iter()
                        .any(|b| &b.id == *id && b.role == role)
                })
                .cloned()
        };
        let lead_id = match opt_id(&["leadBotId", "lead_bot_id"]) {
            Some(id) if !member_ids.contains(&id) => {
                return Err(NodeFail::config(format!(
                    "group_chat {node_id}: leadBotId {id} is not a runnable member"
                )))
            }
            Some(id) => id,
            None => member_with_role(BotRole::Lead).unwrap_or_else(|| member_ids[0].clone()),
        };
        let named_bot = |role: &str, id: String| -> Result<String, NodeFail> {
            match self.bots.iter().find(|b| b.id == id) {
                Some(b) if b.enabled => Ok(id),
                Some(_) => Err(NodeFail::config(format!(
                    "group_chat {node_id}: {role} bot {id} is disabled"
                ))),
                None => Err(NodeFail::config(format!(
                    "group_chat {node_id}: unknown {role} bot {id}"
                ))),
            }
        };
        let decider_id = match opt_id(&["deciderBotId", "decider_bot_id"]) {
            Some(id) => Some(named_bot("decider", id)?),
            None => member_with_role(BotRole::Judge).or_else(|| member_with_role(BotRole::Lead)),
        };
        let reviewer_id = match opt_id(&["reviewerBotId", "reviewer_bot_id"]) {
            Some(id) => Some(named_bot("reviewer", id)?),
            None => member_with_role(BotRole::Reviewer),
        };
        let rework_from = match opt_id(&["reworkFrom", "rework_from"]) {
            Some(id) if !member_ids.contains(&id) => {
                return Err(NodeFail::config(format!(
                    "group_chat {node_id}: reworkFrom {id} is not a runnable member"
                )))
            }
            Some(id) => id,
            None => lead_id.clone(),
        };
        let max_reworks = cfg
            .get("maxReworks")
            .and_then(Value::as_u64)
            .unwrap_or(3)
            .min(MAX_GROUP_REWORKS as u64) as u32;
        let max_turns = cfg
            .get("maxTurns")
            .and_then(Value::as_u64)
            .unwrap_or(12)
            .clamp(1, MAX_GROUP_TURNS as u64) as u32;
        let delegate_ids: Vec<String> = match cfg.get("delegateBotIds").or_else(|| cfg.get("delegate_bot_ids")) {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(a)) => {
                let mut ids = Vec::with_capacity(a.len());
                for v in a {
                    match v.as_str() {
                        Some(s) => ids.push(s.to_string()),
                        None => {
                            return Err(NodeFail::config(format!(
                                "group_chat {node_id}: config.delegateBotIds must contain only bot id strings, got {v}"
                            )))
                        }
                    }
                }
                ids
            }
            Some(other) => {
                return Err(NodeFail::config(format!(
                    "group_chat {node_id}: config.delegateBotIds must be an array of bot ids, got {other}"
                )))
            }
        };

        let task_text = inputs.get("task").map(value_to_text).unwrap_or_default();
        let ctx_text = inputs.get("context").map(value_to_text).unwrap_or_default();

        // One round's speaker order: every member once, cyclically from `start`, with the
        // reviewer moved to the tail so it always speaks last. (rev52: the old "stop at the
        // reviewer" loop silently dropped every member behind a mid-list reviewer.)
        let round_sequence = |start: &str| -> VecDeque<String> {
            let n = member_ids.len();
            let start_idx = member_ids.iter().position(|m| m == start).unwrap_or(0);
            let mut q: VecDeque<String> = (0..n)
                .map(|k| member_ids[(start_idx + k) % n].clone())
                .collect();
            if let Some(rv) = &reviewer_id {
                if let Some(pos) = q.iter().position(|m| m == rv) {
                    q.remove(pos);
                }
                q.push_back(rv.clone());
            }
            q
        };

        let mut transcript: Vec<Value> = Vec::new();
        let mut delegations: Vec<Value> = Vec::new();
        let mut warnings: Vec<String> = Vec::new();
        let mut turns: u32 = 0;
        let mut ok_turns: usize = 0;
        let mut failed_turns: usize = 0;
        let mut rounds: u32 = 1;
        let mut reworks: u32 = 0;
        let mut pending = round_sequence(if mode == "lead" { &lead_id } else { &member_ids[0] });

        let verdict: String = loop {
            let next_id = match pending.pop_front() {
                Some(id) => id,
                None => {
                    break if reviewer_id.is_some() { "pass" } else { "no_reviewer" }.to_string();
                }
            };
            if turns >= max_turns {
                warnings.push(format!("maxTurns={max_turns} reached before the group finished"));
                break "max_turns".to_string();
            }
            // cancel checkpoint: one turn is a full webview turn, so the group stops between turns
            if self.poll_cancel() {
                return Err(NodeFail::config(format!(
                    "group_chat {node_id}: cancelled by user"
                )));
            }
            if turns > 0 {
                // every turn after the first is an extra dispatch beyond the one the reducer
                // charged for this node — charged before the turn runs (pool F5)
                let (st, _) = reduce_graph(
                    &self.project.graph,
                    &self.state,
                    &GraphInput::Fanout {
                        node_id: node_id.to_string(),
                        extra: 1,
                        now: self.now,
                    },
                );
                self.state = st;
            }
            turns += 1;
            let bot = match self.bots.iter().find(|b| b.id == next_id).cloned() {
                Some(b) => b,
                None => {
                    return Err(NodeFail::config(format!(
                        "group_chat {node_id}: unknown bot {next_id}"
                    )))
                }
            };
            let is_review = reviewer_id.as_deref() == Some(next_id.as_str());
            let task = group_turn_task(&task_text, &bot, is_review, rounds, reworks);
            let mut context = String::new();
            // The group transcript goes first: `assemble_prompt` truncates the context artifact
            // head-first at MAX_ARTIFACT_CHARS, so a long upstream context must never push the
            // newest turns out of the window (rev52). The upstream text is capped on its own too.
            if !transcript.is_empty() {
                context.push_str("## 群聊记录\n");
                context.push_str(&render_group_transcript(
                    &transcript,
                    MAX_ARTIFACT_CHARS.saturating_sub(240),
                ));
                context.push_str("\n\n");
            }
            if !ctx_text.trim().is_empty() {
                context.push_str("## 上游输入\n");
                context.push_str(&truncate_chars(ctx_text.trim(), 1200));
                context.push('\n');
            }
            let tag = format!("r{rounds}-t{turns}-{next_id}");
            let outcome = self.group_turn(
                node_id,
                &node.title,
                &node.config,
                &bot,
                &tag,
                &task,
                &context,
                attempt,
                runner,
            );
            let mut entry = json!({
                "round": rounds,
                "botId": next_id,
                "name": bot.name,
                "role": bot.role,
                "kind": if is_review { "review" } else { "work" },
                "status": "done",
                "text": "",
            });
            let text: String;
            match outcome {
                Ok(t) => {
                    ok_turns += 1;
                    text = t;
                    entry["text"] = json!(text);
                    self.record_event_bot(
                        "node.group_turn",
                        Some(node_id.to_string()),
                        Some(next_id.clone()),
                        Some(format!("round {rounds} · done ({} chars)", text.chars().count())),
                    )?;
                }
                Err(e) => {
                    failed_turns += 1;
                    text = String::new();
                    entry["status"] = json!("failed");
                    entry["error"] = json!(e);
                    self.record_event_bot(
                        "node.group_turn",
                        Some(node_id.to_string()),
                        Some(next_id.clone()),
                        Some(format!("round {rounds} · failed: {e}")),
                    )?;
                }
            }

            // ---- reviewer: the Checker gate (OpenMausBot's Nib/Vera) ----
            if is_review {
                let (v, reason) = parse_verdict(&text);
                match v {
                    "pass" => {
                        entry["verdict"] = json!("pass");
                        transcript.push(entry);
                        break "pass".to_string();
                    }
                    "rework" => {
                        entry["verdict"] = json!("rework");
                        if !reason.is_empty() {
                            entry["reason"] = json!(reason);
                        }
                        transcript.push(entry);
                        reworks += 1;
                        if reworks > max_reworks {
                            warnings.push(format!(
                                "reviewer still asked for rework after {max_reworks} rework round(s)"
                            ));
                            break "rounds_exhausted".to_string();
                        }
                        rounds += 1;
                        pending = round_sequence(&rework_from);
                        continue;
                    }
                    _ => {
                        // fails open (OpenMausBot: the Checker answers "pass" only when it found
                        // nothing; a review that names no verdict must not trap the group)
                        entry["verdict"] = json!("pass");
                        transcript.push(entry);
                        warnings.push(format!(
                            "reviewer {next_id} gave no VERDICT line in round {rounds}; treated as pass"
                        ));
                        break "pass".to_string();
                    }
                }
            }
            transcript.push(entry);

            // ---- delegation: hand a side task to another bot on a fresh thread ----
            if let Some((target_raw, dtask)) = parse_delegate(&text) {
                let target = self
                    .bots
                    .iter()
                    .find(|b| {
                        b.id == target_raw
                            || b.name == target_raw
                            || b.name.eq_ignore_ascii_case(&target_raw)
                    })
                    .cloned();
                let why: Option<String> = match &target {
                    None => Some(format!("unknown bot {target_raw}")),
                    Some(t) if !t.enabled => Some(format!("bot {} is disabled", t.id)),
                    Some(t) if !delegate_ids.is_empty() && !delegate_ids.contains(&t.id) => {
                        Some(format!("bot {} is not in delegateBotIds", t.id))
                    }
                    Some(_) if turns >= max_turns => Some(format!("maxTurns={max_turns} reached")),
                    Some(_) => None,
                };
                match (target, why) {
                    (Some(t), None) => {
                        if self.poll_cancel() {
                            return Err(NodeFail::config(format!(
                                "group_chat {node_id}: cancelled by user"
                            )));
                        }
                        let (st, _) = reduce_graph(
                            &self.project.graph,
                            &self.state,
                            &GraphInput::Fanout {
                                node_id: node_id.to_string(),
                                extra: 1,
                                now: self.now,
                            },
                        );
                        self.state = st;
                        turns += 1;
                        // fresh thread: only the delegated task, no group transcript
                        let dtask_full = format!(
                            "[群聊委派] 群成员「{}」把这件事交给你，独立完成后直接给结果：\n{}",
                            bot.name, dtask
                        );
                        let dtag = format!("r{rounds}-t{turns}-del-{}", t.id);
                        let dout = self.group_turn(
                            node_id,
                            &node.title,
                            &node.config,
                            &t,
                            &dtag,
                            &dtask_full,
                            "",
                            attempt,
                            runner,
                        );
                        let mut dentry = json!({
                            "round": rounds,
                            "botId": t.id,
                            "name": t.name,
                            "role": t.role,
                            "kind": "delegate",
                            "delegatedBy": next_id,
                            "status": "done",
                            "text": "",
                        });
                        let dstatus = match dout {
                            Ok(dt) => {
                                ok_turns += 1;
                                dentry["text"] = json!(dt);
                                self.record_event_bot(
                                    "node.group_delegate",
                                    Some(node_id.to_string()),
                                    Some(t.id.clone()),
                                    Some(format!("from {next_id}: done ({} chars)", dt.chars().count())),
                                )?;
                                "done"
                            }
                            Err(e) => {
                                failed_turns += 1;
                                dentry["status"] = json!("failed");
                                dentry["error"] = json!(e);
                                self.record_event_bot(
                                    "node.group_delegate",
                                    Some(node_id.to_string()),
                                    Some(t.id.clone()),
                                    Some(format!("from {next_id}: failed: {e}")),
                                )?;
                                "failed"
                            }
                        };
                        transcript.push(dentry);
                        delegations.push(json!({
                            "round": rounds,
                            "by": next_id,
                            "to": t.id,
                            "status": dstatus,
                        }));
                    }
                    (_, why) => {
                        let why = why.unwrap_or_else(|| "cannot delegate".to_string());
                        warnings.push(format!("delegate from {next_id} skipped: {why}"));
                        self.record_event_bot(
                            "node.group_delegate",
                            Some(node_id.to_string()),
                            Some(next_id.clone()),
                            Some(format!("skipped: {why}")),
                        )?;
                    }
                }
            }

            // ---- responder routing: @mention > lead NEXT > auto decider > round-robin ----
            // a failed turn has no text to route on; an explicit `@mention` / lead `NEXT:` may
            // also re-open a drained ring (OpenMausBot: the mentioned bot answers either way)
            if text.is_empty() {
                continue;
            }
            let routed = mention_target(&text, &next_id, &member_ids, &self.bots).or_else(|| {
                if mode == "lead" && next_id == lead_id {
                    next_line_target(&text, &next_id, &member_ids, &self.bots)
                } else {
                    None
                }
            });
            if let Some(target) = routed {
                if let Some(pos) = pending.iter().position(|m| m == &target) {
                    pending.remove(pos);
                }
                pending.push_front(target);
                continue;
            }
            if mode == "auto" && !pending.is_empty() {
                if let Some(dec) = decider_id.clone() {
                    if turns >= max_turns {
                        warnings.push(format!(
                            "maxTurns={max_turns} reached before decider {dec} could pick the next speaker"
                        ));
                        continue;
                    }
                    if self.poll_cancel() {
                        return Err(NodeFail::config(format!(
                            "group_chat {node_id}: cancelled by user"
                        )));
                    }
                    let (st, _) = reduce_graph(
                        &self.project.graph,
                        &self.state,
                        &GraphInput::Fanout {
                            node_id: node_id.to_string(),
                            extra: 1,
                            now: self.now,
                        },
                    );
                    self.state = st;
                    turns += 1;
                    let dec_bot = match self.bots.iter().find(|b| b.id == dec).cloned() {
                        Some(b) => b,
                        None => continue,
                    };
                    let (choice, dec_err) = self.group_decide(
                        node_id, &node, &dec_bot, &task_text, &next_id, &pending, rounds, turns,
                        attempt, runner,
                    );
                    if let Some(err) = dec_err {
                        failed_turns += 1;
                        warnings.push(format!(
                            "decider {dec} turn failed: {err}; fell back to round-robin"
                        ));
                        self.record_event_bot(
                            "node.group_decider",
                            Some(node_id.to_string()),
                            Some(dec.clone()),
                            Some(format!("turn failed: {err}; fell back to round-robin")),
                        )?;
                        continue;
                    }
                    // the decider turn itself completed: `turns == ok + failed` stays exact
                    ok_turns += 1;
                    match choice {
                        Some(idx) if idx >= 1 && idx <= pending.len() => {
                            let picked = pending.remove(idx - 1).unwrap();
                            pending.push_front(picked);
                            self.record_event_bot(
                                "node.group_decider",
                                Some(node_id.to_string()),
                                Some(dec.clone()),
                                Some(format!("picked #{idx}")),
                            )?;
                        }
                        Some(_) => {
                            // the "several members" option: keep the round-robin order
                            self.record_event_bot(
                                "node.group_decider",
                                Some(node_id.to_string()),
                                Some(dec.clone()),
                                Some("picked all remaining members".to_string()),
                            )?;
                        }
                        None => {
                            warnings.push(format!(
                                "decider {dec} gave no usable choice; fell back to round-robin"
                            ));
                            self.record_event_bot(
                                "node.group_decider",
                                Some(node_id.to_string()),
                                Some(dec.clone()),
                                Some("no usable choice; fell back to round-robin".to_string()),
                            )?;
                        }
                    }
                }
            }
        };

        if ok_turns == 0 {
            return Err(NodeFail::retryable(format!(
                "group_chat {node_id}: all {failed_turns} turn(s) failed{}",
                if warnings.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", warnings.join("; "))
                }
            )));
        }
        let out = render_group_transcript(&transcript, usize::MAX);
        Ok(json!({
            "out": out,
            "verdict": verdict,
            "rounds": rounds,
            "reworks": reworks,
            "turns": turns,
            "ok": ok_turns,
            "failed": failed_turns,
            "transcript": transcript,
            "delegations": delegations,
            "skipped": skipped,
            "warnings": warnings,
        }))
    }

    /// One group-chat turn: assembles the layered prompt for `bot` with `task` / `context`, runs
    /// it and writes the tagged artifact (`{node}-{tag}-{attempt}.md`). `Err` = failed turn
    /// (runner error or an empty reply) — the group records it and moves on, like `bot_pool`.
    #[allow(clippy::too_many_arguments)]
    fn group_turn<R: NodeRunner>(
        &mut self,
        node_id: &str,
        title: &str,
        config: &Value,
        bot: &Bot,
        tag: &str,
        task: &str,
        context: &str,
        attempt: u32,
        runner: &R,
    ) -> Result<String, String> {
        let mut tin: BTreeMap<String, Value> = BTreeMap::new();
        tin.insert("task".to_string(), Value::String(task.to_string()));
        tin.insert("context".to_string(), Value::String(context.to_string()));
        let req = self.chat_request_for(node_id, title, config, &tin, attempt, bot);
        let out = runner.run(&req)?;
        let value = self.finalize_reply(node_id, Some(tag), attempt, out)?;
        let body = value.get("out").and_then(Value::as_str).unwrap_or("").trim().to_string();
        let raw = value.get("raw").and_then(Value::as_str).unwrap_or("").trim().to_string();
        let text = if body.is_empty() { raw } else { body };
        if text.is_empty() {
            return Err("empty reply".to_string());
        }
        Ok(text)
    }

    /// OpenMausBot's Auto responder mapped onto a muse bot: ask `decider` which of the `pending`
    /// members speaks next. Returns the 1-based choice (`pending.len() + 1` = "several members",
    /// keep the order) or `None` when the reply is unusable — the caller then fails open to the
    /// round-robin order. The second element is the turn error when the decider dispatch itself
    /// failed (rev52: the caller counts that as a failed turn instead of a clean fallback).
    /// Costs one dispatch (the caller charges it before calling).
    #[allow(clippy::too_many_arguments)]
    fn group_decide<R: NodeRunner>(
        &mut self,
        node_id: &str,
        node: &musedesk_core::domain::Node,
        decider: &Bot,
        task: &str,
        speaker: &str,
        pending: &VecDeque<String>,
        round: u32,
        turns: u32,
        attempt: u32,
        runner: &R,
    ) -> (Option<usize>, Option<String>) {
        let names: Vec<(String, String)> = pending
            .iter()
            .map(|id| {
                let b = self.bots.iter().find(|b| &b.id == id);
                (
                    b.map(|b| b.name.clone()).unwrap_or_else(|| id.clone()),
                    b.map(|b| format!("{:?}", b.role).to_lowercase()).unwrap_or_default(),
                )
            })
            .collect();
        let mut prompt = String::from("你是群聊主持人，只负责点名下一位发言者。\n");
        if !task.trim().is_empty() {
            prompt.push_str(&format!("任务：{}\n", truncate_chars(task.trim(), 400)));
        }
        prompt.push_str(&format!("刚才发言的是：{speaker}\n"));
        prompt.push_str("接下来可以发言的成员：\n");
        for (i, (name, role)) in names.iter().enumerate() {
            prompt.push_str(&format!("{}. {}（{role}）\n", i + 1, name));
        }
        prompt.push_str(&format!("{}. 全部按顺序发言\n", names.len() + 1));
        prompt.push_str(&format!(
            "只回复一个编号（1 到 {} 之间的整数），不要解释。",
            names.len() + 1
        ));
        let tag = format!("r{round}-t{turns}-dec-{}", decider.id);
        let text = match self.group_turn(
            node_id,
            &node.title,
            &node.config,
            decider,
            &tag,
            &prompt,
            "",
            attempt,
            runner,
        ) {
            Ok(t) => t,
            Err(e) => return (None, Some(e)),
        };
        (parse_choice(&text, names.len() + 1), None)
    }

    // -- P8.36: video_generate (site async task) / video_compose (local ffmpeg) -----------

    /// `video_generate`: muse2api's async task flow as one blocking node.
    ///
    /// `submit` (busy -> backoff, at most `busyRetries`) -> `poll` every `pollMs` until the
    /// driver reports `completed` / `failed` -> `download` (Io retried twice) -> the mp4 is
    /// written as a binary artifact and the task row is persisted in `video/tasks.json` after
    /// every state change. `timeoutSec` is the whole budget from submit; the poll loop checks
    /// `poll_cancel` every tick and cancels the remote task on the way out.
    fn run_video<R: NodeRunner>(
        &mut self,
        node_id: &str,
        inputs: &BTreeMap<String, Value>,
        attempt: u32,
        runner: &R,
    ) -> Result<Value, NodeFail> {
        let node = self
            .project
            .graph
            .nodes
            .iter()
            .find(|n| n.id == node_id)
            .cloned()
            .ok_or_else(|| NodeFail::config(format!("unknown node: {node_id}")))?;
        let cfg = VideoConfig::from_node(&node.config)
            .map_err(|e| NodeFail::config(format!("video_generate {node_id}: {e}")))?;

        let from_input = inputs.get("prompt").map(value_to_text).unwrap_or_default();
        let base = if from_input.trim().is_empty() {
            cfg.prompt.clone()
        } else {
            from_input
        };
        let base = base.trim().to_string();
        if base.is_empty() {
            return Err(NodeFail::config(format!(
                "video_generate {node_id}: prompt is empty (connect the `prompt` input or set config.prompt)"
            )));
        }
        let context = inputs.get("context").map(value_to_text).unwrap_or_default();
        let prompt = if context.trim().is_empty() {
            base
        } else {
            format!("{base}\n\n{}", context.trim())
        };

        if cfg.bot_id.trim().is_empty() {
            return Err(NodeFail::config(format!(
                "video_generate {node_id}: config.botId is required (the bound account webview runs the task)"
            )));
        }
        let bot_id = cfg.bot_id.trim().to_string();
        let bot = self
            .bots
            .iter()
            .find(|b| b.id == bot_id)
            .ok_or_else(|| NodeFail::config(format!("video_generate {node_id}: unknown bot {bot_id}")))?;
        if !bot.enabled {
            return Err(NodeFail::config(format!(
                "video_generate {node_id}: bot {bot_id} is disabled"
            )));
        }
        let account_id = bot.account_id.clone();

        let first_frame = inputs
            .get("firstFrame")
            .map(value_to_text)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let ref_images = ref_images_from(inputs.get("refImages"), cfg.max_ref_images)
            .map_err(|e| NodeFail::config(format!("video_generate {node_id}: {e}")))?;

        let now = self.now;
        let task_id = crate::video::task_id(&self.project.id, node_id, attempt, now);
        let submit = VideoSubmit {
            prompt,
            first_frame,
            ref_images,
            duration_sec: cfg.duration_sec,
            aspect: cfg.aspect.clone(),
            model: cfg.model.clone(),
            account_id: account_id.clone(),
            bot_id: bot_id.clone(),
            project_id: self.project.id.clone(),
            node_id: node_id.to_string(),
            attempt,
        };
        let mut task = VideoTask::queued(&task_id, &submit, now);

        // muse2api TaskManager: rows left unfinished by a previous process become `interrupted`
        if self.persist {
            if let Ok(ids) =
                VideoTaskStore::new(self.store.clone(), &self.project.id).recover_interrupted(now)
            {
                for id in ids {
                    self.record_event_bot(
                        "node.video_task",
                        Some(node_id.to_string()),
                        Some(bot_id.clone()),
                        Some(format!("{id} interrupted (app restarted mid-task)")),
                    )?;
                }
            }
        }

        // -- submit: busy -> backoff (pollMs, 2x, capped 8 s) up to `busyRetries` -------------
        let mut busy_left = cfg.busy_retries;
        let mut backoff = cfg.poll_ms.max(1);
        let deadline = Instant::now() + Duration::from_secs(cfg.timeout_sec);
        task.status = VideoStatus::Submitting;
        task.updated_at = now;
        save_video_task(&self.store, self.persist, &self.project.id, &task)?;
        loop {
            if self.poll_cancel() {
                // rev58: only a task that already has a remote id can be cancelled on the site
                Self::cancel_remote_if_started(runner, &task);
                task.status = VideoStatus::Cancelled;
                task.error = Some("cancelled by user".into());
                let _ = save_video_task(&self.store, self.persist, &self.project.id, &task);
                return Err(NodeFail::config(format!(
                    "video_generate {node_id}: cancelled by user"
                )));
            }
            // NOTE 3: the busy backoff sleep is clamped to the remaining budget, so this catches
            // the moment the deadline is reached without ever oversleeping the ladder.
            if Instant::now() >= deadline {
                return Err(self.video_timeout(runner, node_id, &mut task, &bot_id, cfg.timeout_sec));
            }
            match runner.video(&VideoAction::Submit(submit.clone())) {
                Ok(VideoReply::Task(snap)) => {
                    absorb_video(&mut task, snap);
                    break;
                }
                Ok(VideoReply::Bytes(_)) => {
                    return Err(NodeFail::config(format!(
                        "video_generate {node_id}: driver returned bytes for submit"
                    )))
                }
                Err(e) if matches!(e, VideoError::Busy(_)) && busy_left > 0 => {
                    // NOTE 3: the busy backoff must never sleep past the deadline — clamp the
                    // wait to what is left, and time out once nothing is left.
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err(self.video_timeout(
                            runner,
                            node_id,
                            &mut task,
                            &bot_id,
                            cfg.timeout_sec,
                        ));
                    }
                    busy_left -= 1;
                    task.warnings
                        .push(format!("submit busy: {} (retry)", e.message()));
                    save_video_task(&self.store, self.persist, &self.project.id, &task)?;
                    self.record_event_bot(
                        "node.video_task",
                        Some(node_id.to_string()),
                        Some(bot_id.clone()),
                        Some(format!("{task_id} submit busy, retrying: {}", e.message())),
                    )?;
                    std::thread::sleep(Duration::from_millis(backoff).min(remaining));
                    backoff = backoff.saturating_mul(2).min(MAX_BUSY_BACKOFF_MS);
                    continue;
                }
                Err(e) => return Err(self.fail_video(runner, node_id, &mut task, e, &bot_id)),
            }
        }
        save_video_task(&self.store, self.persist, &self.project.id, &task)?;
        self.record_event_bot(
            "node.video_task",
            Some(node_id.to_string()),
            Some(bot_id.clone()),
            Some(format!(
                "{task_id} submitted ({}s, {})",
                cfg.duration_sec, cfg.aspect
            )),
        )?;

        // -- poll until a terminal snapshot ------------------------------------------------
        let mut poll_busy_left = cfg.busy_retries;
        loop {
            if task.status == VideoStatus::Completed {
                break;
            }
            if task.status == VideoStatus::Failed {
                let msg = task
                    .error
                    .clone()
                    .unwrap_or_else(|| "site reported failure".into());
                return Err(self.fail_video(
                    runner,
                    node_id,
                    &mut task,
                    VideoError::Config(msg),
                    &bot_id,
                ));
            }
            // NOTE 2: a snapshot can come back already terminal (cancelled on the site, or the
            // row was interrupted by a restart) — stop polling instead of spinning to the deadline.
            if matches!(task.status, VideoStatus::Cancelled | VideoStatus::Interrupted) {
                let fallback = if task.status == VideoStatus::Cancelled {
                    "cancelled on the site".to_string()
                } else {
                    "interrupted".to_string()
                };
                let msg = task.error.clone().unwrap_or(fallback);
                let st = task.status.as_str();
                return Err(self.fail_video(
                    runner,
                    node_id,
                    &mut task,
                    VideoError::Config(format!("task {st}: {msg}")),
                    &bot_id,
                ));
            }
            if self.poll_cancel() {
                // rev58: only a task that already has a remote id can be cancelled on the site
                Self::cancel_remote_if_started(runner, &task);
                task.status = VideoStatus::Cancelled;
                task.error = Some("cancelled by user".into());
                let _ = save_video_task(&self.store, self.persist, &self.project.id, &task);
                return Err(NodeFail::config(format!(
                    "video_generate {node_id}: cancelled by user"
                )));
            }
            if Instant::now() >= deadline {
                return Err(self.video_timeout(runner, node_id, &mut task, &bot_id, cfg.timeout_sec));
            }
            match runner.video(&VideoAction::Poll {
                task_id: task_id.clone(),
                account_id: account_id.clone(),
                remote_id: task.remote_id.clone(),
            }) {
                Ok(VideoReply::Task(snap)) => {
                    let before = (task.status, task.progress);
                    absorb_video(&mut task, snap);
                    save_video_task(&self.store, self.persist, &self.project.id, &task)?;
                    if (task.status, task.progress) != before {
                        self.record_event_bot(
                            "node.video_task",
                            Some(node_id.to_string()),
                            Some(bot_id.clone()),
                            Some(format!(
                                "{task_id} {} {}%",
                                task.status.as_str(),
                                task.progress
                            )),
                        )?;
                    }
                }
                Ok(VideoReply::Bytes(_)) => {
                    return Err(NodeFail::config(format!(
                        "video_generate {node_id}: driver returned bytes for poll"
                    )))
                }
                Err(e) if matches!(e, VideoError::Busy(_)) && poll_busy_left > 0 => {
                    poll_busy_left -= 1;
                    // rev58 (rev55 NOTE): clamp the poll sleep to the deadline as well — with a
                    // large pollMs (up to 60 s) the old sleep overslept timeoutSec by up to one
                    // poll interval before the loop-top check could time out.
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    std::thread::sleep(Duration::from_millis(cfg.poll_ms).min(remaining));
                    continue;
                }
                Err(e) => return Err(self.fail_video(runner, node_id, &mut task, e, &bot_id)),
            }
            if !task.status.is_terminal() {
                let remaining = deadline.saturating_duration_since(Instant::now());
                std::thread::sleep(Duration::from_millis(cfg.poll_ms).min(remaining));
            }
        }

        // -- download (Io retried twice) ---------------------------------------------------
        task.status = VideoStatus::Downloading;
        save_video_task(&self.store, self.persist, &self.project.id, &task)?;
        let mut dl_left = crate::video::DOWNLOAD_RETRIES;
        let bytes = loop {
            match runner.video(&VideoAction::Download {
                task_id: task_id.clone(),
                account_id: account_id.clone(),
                remote_id: task.remote_id.clone(),
                url: task.url.clone(),
            }) {
                Ok(VideoReply::Bytes(b)) => break b,
                Ok(VideoReply::Task(_)) => {
                    return Err(NodeFail::config(format!(
                        "video_generate {node_id}: driver returned a task for download"
                    )))
                }
                Err(e) if matches!(e, VideoError::Io(_)) && dl_left > 0 => {
                    dl_left -= 1;
                    task.warnings
                        .push(format!("download failed: {} (retry)", e.message()));
                    // rev60 (rev58 NOTE): clamp the download retry sleep by the generation
                    // deadline, like the submit / poll sleeps — pollMs can be 60 s, so the old
                    // bare `sleep(poll_ms)` overslept two retries by up to 120 s past the budget.
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    std::thread::sleep(Duration::from_millis(cfg.poll_ms).min(remaining));
                    continue;
                }
                Err(e) => return Err(self.fail_video(runner, node_id, &mut task, e, &bot_id)),
            }
        };
        if bytes.is_empty() {
            return Err(self.fail_video(
                runner,
                node_id,
                &mut task,
                VideoError::Io("downloaded 0 bytes".into()),
                &bot_id,
            ));
        }
        if task.width == 0 || task.height == 0 {
            if let Some((w, h)) = mp4_dimensions(&bytes) {
                task.width = w;
                task.height = h;
            }
        }
        let file = if self.persist {
            let path = self
                .store
                .write_artifact_bytes(&self.project.id, node_id, &task_id, attempt, "mp4", &bytes)
                .map_err(|e| NodeFail::retryable(e.to_string()))?;
            self.record_event(
                "node.artifact",
                Some(node_id.to_string()),
                Some(path.to_string_lossy().to_string()),
            )?;
            path.file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default()
        } else {
            String::new()
        };
        task.file = if file.is_empty() { None } else { Some(file.clone()) };
        task.status = VideoStatus::Completed;
        task.progress = 100;
        task.completed_at = Some(now);
        task.updated_at = now;
        task.error = None;
        save_video_task(&self.store, self.persist, &self.project.id, &task)?;
        self.record_event_bot(
            "node.video_task",
            Some(node_id.to_string()),
            Some(bot_id.clone()),
            Some(format!("{task_id} completed: {file}")),
        )?;
        Ok(json!({
            "status": "completed",
            "video": {
                "taskId": task_id,
                "status": "completed",
                "progress": 100,
                "url": task.url,
                "file": file,
                "width": task.width,
                "height": task.height,
                "durationSec": task.duration_sec,
                "aspect": task.aspect,
                "durationMs": task.duration_ms,
            },
            "file": file,
        }))
    }

    /// Marks a video task failed, persists the row, records the event and turns the error into
    /// the node failure (retryable only for Busy / Timeout / Io). rev58: also dismisses the
    /// lightbox the poll may have left open on the account page (a failure has no download step
    /// that would close it).
    fn fail_video<R: NodeRunner>(
        &mut self,
        runner: &R,
        node_id: &str,
        task: &mut VideoTask,
        err: VideoError,
        bot_id: &str,
    ) -> NodeFail {
        Self::dismiss_video_lightbox(runner, task);
        task.status = VideoStatus::Failed;
        task.error = Some(err.to_string());
        task.updated_at = self.now;
        let _ = save_video_task(&self.store, self.persist, &self.project.id, task);
        let _ = self.record_event_bot(
            "node.video_task",
            Some(node_id.to_string()),
            Some(bot_id.to_string()),
            Some(format!("failed: {err}")),
        );
        let msg = format!("video_generate {node_id}: {err}");
        if err.retryable() {
            NodeFail::retryable(msg)
        } else {
            NodeFail::config(msg)
        }
    }

    /// rev58: a task counts as started once submit returned — either it already has a remote
    /// id, or it is past the submitting phase. The v2 chat flow gets the uuid only with the
    /// final video bubble, so a task that is still generating has no remote id yet and must
    /// still be cancellable.
    fn video_started(task: &VideoTask) -> bool {
        task.remote_id.is_some()
            || !matches!(task.status, VideoStatus::Submitting | VideoStatus::Queued)
    }

    /// rev58: only a started task has something to cancel on the site — before submit returned
    /// a Cancel would click whatever stop button is on the page instead of this task's.
    fn cancel_remote_if_started<R: NodeRunner>(runner: &R, task: &VideoTask) {
        if Self::video_started(task) {
            let _ = runner.video(&VideoAction::Cancel {
                task_id: task.task_id.clone(),
                account_id: task.account_id.clone(),
                remote_id: task.remote_id.clone(),
            });
        }
    }

    /// rev58: the poll opens the lightbox to mount the player; a failure or a timeout has no
    /// download step that would close it — dismiss it directly (no page ensure / navigation).
    /// Only a started task can have opened the lightbox: a submit failure has nothing to
    /// dismiss and the desktop eval would activate (and focus) the account window for nothing.
    fn dismiss_video_lightbox<R: NodeRunner>(runner: &R, task: &VideoTask) {
        if Self::video_started(task) {
            let _ = runner.video(&VideoAction::CloseLightbox {
                account_id: task.account_id.clone(),
            });
        }
    }

    /// P8.36 (rev55): the one "timed out waiting for the site" path — shared by the submit busy
    /// backoff and the poll loop. Cancels the remote task (only when it was started), dismisses
    /// the lightbox, marks the row failed with `timeout after Ns`, records one `node.video_task`
    /// event and fails retryable.
    fn video_timeout<R: NodeRunner>(
        &mut self,
        runner: &R,
        node_id: &str,
        task: &mut VideoTask,
        bot_id: &str,
        timeout_sec: u64,
    ) -> NodeFail {
        Self::cancel_remote_if_started(runner, task);
        Self::dismiss_video_lightbox(runner, task);
        task.status = VideoStatus::Failed;
        task.error = Some(format!("timeout after {timeout_sec}s"));
        let _ = save_video_task(&self.store, self.persist, &self.project.id, task);
        let _ = self.record_event_bot(
            "node.video_task",
            Some(node_id.to_string()),
            Some(bot_id.to_string()),
            Some(format!("{} timeout after {}s", task.task_id, timeout_sec)),
        );
        NodeFail::retryable(format!(
            "video_generate {node_id}: timed out after {timeout_sec}s (task {})",
            task.task_id
        ))
    }

    /// `video_compose`: local ffmpeg. `clips` (JSON array of artifact names / absolute paths,
    /// or one `{ file }` object) are fitted into the `aspect` + `height` canvas with
    /// `contain` (letterbox) or `cover` (crop) — never stretched — and concatenated into one
    /// mp4 artifact. A missing ffmpeg is a deterministic config error.
    fn run_compose(
        &mut self,
        node_id: &str,
        inputs: &BTreeMap<String, Value>,
        attempt: u32,
    ) -> Result<Value, NodeFail> {
        let node = self
            .project
            .graph
            .nodes
            .iter()
            .find(|n| n.id == node_id)
            .cloned()
            .ok_or_else(|| NodeFail::config(format!("unknown node: {node_id}")))?;
        let cfg = ComposeConfig::from_node(&node.config)
            .map_err(|e| NodeFail::config(format!("video_compose {node_id}: {e}")))?;
        let clips = compose_clips(inputs.get("clips").unwrap_or(&Value::Null))
            .map_err(|e| NodeFail::config(format!("video_compose {node_id}: {e}")))?;
        if clips.is_empty() {
            return Err(NodeFail::config(format!(
                "video_compose {node_id}: clips is empty (connect a video node's `video`/`file` or a JSON array of clip names)"
            )));
        }
        let artifacts = self.store.project_dir(&self.project.id).join("artifacts");
        let resolve = |raw: &str| -> PathBuf {
            let p = Path::new(raw);
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                artifacts.join(raw)
            }
        };
        let mut paths: Vec<PathBuf> = Vec::with_capacity(clips.len());
        for c in &clips {
            let p = resolve(c);
            if !p.is_file() {
                return Err(NodeFail::config(format!(
                    "video_compose {node_id}: clip not found: {c}"
                )));
            }
            paths.push(p);
        }
        let audio_raw = inputs
            .get("audio")
            .map(value_to_text)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let audio_path = match audio_raw {
            Some(a) => {
                let p = resolve(&a);
                if !p.is_file() {
                    return Err(NodeFail::config(format!(
                        "video_compose {node_id}: audio not found: {a}"
                    )));
                }
                Some(p)
            }
            None => None,
        };
        let ffmpeg = if cfg.ffmpeg_path.trim().is_empty() {
            "ffmpeg".to_string()
        } else {
            cfg.ffmpeg_path.clone()
        };
        let out_tmp = self
            .store
            .project_dir(&self.project.id)
            .join("video")
            .join(format!("compose-{attempt}-{}.mp4", std::process::id()));
        if let Some(parent) = out_tmp.parent() {
            std::fs::create_dir_all(parent).map_err(|e| NodeFail::retryable(e.to_string()))?;
        }
        let args = compose_args(&paths, audio_path.as_deref(), &out_tmp, &cfg)
            .map_err(|e| NodeFail::config(format!("video_compose {node_id}: {e}")))?;
        // rev64: `-af apad` is unbounded and `-shortest` is the only thing that ends it, so the
        // child runs under a wall-clock cap (`timeoutSec`, default 120 s): a hung ffmpeg (or a
        // build that does not honour `-shortest` here) is killed instead of writing frames until
        // the disk fills.
        let mut cmd = std::process::Command::new(&ffmpeg);
        cmd.args(&args);
        let tail = |bytes: &[u8]| -> String {
            let text = String::from_utf8_lossy(bytes);
            text.chars()
                .rev()
                .take(400)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<String>()
                .trim()
                .to_string()
        };
        let outcome = run_child_with_timeout(&mut cmd, Duration::from_secs(cfg.timeout_sec))
            .map_err(|e| match e {
                ChildError::Spawn(m) => NodeFail::config(format!(
                    "video_compose {node_id}: ffmpeg not found ({ffmpeg}): {m}"
                )),
                ChildError::Log(m) => NodeFail::config(format!(
                    "video_compose {node_id}: cannot capture ffmpeg stderr: {m}"
                )),
                ChildError::Kill(m) => NodeFail::config(format!(
                    "video_compose {node_id}: cannot kill ffmpeg ({ffmpeg}) at the {}s cap: {m}",
                    cfg.timeout_sec
                )),
                ChildError::Wait(m) => NodeFail::config(format!(
                    "video_compose {node_id}: cannot wait for ffmpeg ({ffmpeg}): {m}"
                )),
            })?;
        let (status, stderr) = match outcome {
            ChildOutcome::Exited { status, stderr } => (status, stderr),
            ChildOutcome::TimedOut { secs, stderr } => {
                let _ = std::fs::remove_file(&out_tmp);
                return Err(NodeFail::config(format!(
                    "video_compose {node_id}: ffmpeg timed out after {secs}s and was killed (raise config.timeoutSec, max 3600, for a longer compose): {}",
                    tail(&stderr)
                )));
            }
        };
        if !status.success() {
            let _ = std::fs::remove_file(&out_tmp);
            return Err(NodeFail::config(format!(
                "video_compose {node_id}: ffmpeg exited with {status}: {}",
                tail(&stderr)
            )));
        }
        let bytes = std::fs::read(&out_tmp).map_err(|e| {
            NodeFail::retryable(format!(
                "video_compose {node_id}: cannot read ffmpeg output: {e}"
            ))
        })?;
        let _ = std::fs::remove_file(&out_tmp);
        let (w, h) = mp4_dimensions(&bytes).unwrap_or_else(|| cfg.size());
        let file = if self.persist {
            let path = self
                .store
                .write_artifact_bytes(&self.project.id, node_id, "compose", attempt, "mp4", &bytes)
                .map_err(|e| NodeFail::retryable(e.to_string()))?;
            self.record_event(
                "node.artifact",
                Some(node_id.to_string()),
                Some(path.to_string_lossy().to_string()),
            )?;
            path.file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default()
        } else {
            String::new()
        };
        self.record_event_bot(
            "node.video_task",
            Some(node_id.to_string()),
            None,
            Some(format!("composed {file} ({w}x{h}, {})", cfg.fit)),
        )?;
        Ok(json!({
            "status": "completed",
            "video": {
                "status": "completed",
                "file": file,
                "width": w,
                "height": h,
                "fps": cfg.fps,
                "aspect": cfg.aspect,
                "fit": cfg.fit,
            },
            "file": file,
        }))
    }

    fn build_request(
        &self,
        node_id: &str,
        kind: NodeKind,
        inputs: &BTreeMap<String, Value>,
        attempt: u32,
    ) -> Result<NodeRequest, NodeFail> {
        let node = self
            .project
            .graph
            .nodes
            .iter()
            .find(|n| n.id == node_id)
            .ok_or_else(|| NodeFail::config(format!("unknown node: {node_id}")))?;

        if kind == NodeKind::BotChat {
            // R3: a missing / unknown / disabled botId is a node-config error — retrying the same
            // frozen config cannot change the outcome, so it fails on the first attempt.
            let bid = node
                .config
                .get("botId")
                .or_else(|| node.config.get("bot_id"))
                .and_then(Value::as_str)
                .ok_or_else(|| NodeFail::config(format!("node {node_id}: config.botId is required")))?;
            let bot = self
                .bots
                .iter()
                .find(|b| b.id == bid)
                .ok_or_else(|| NodeFail::config(format!("node {node_id}: unknown bot {bid}")))?;
            if !bot.enabled {
                return Err(NodeFail::config(format!(
                    "node {node_id}: bot {bid} is disabled"
                )));
            }
            return Ok(self.chat_request_for(
                node_id,
                &node.title,
                &node.config,
                inputs,
                attempt,
                bot,
            ));
        }

        Ok(NodeRequest {
            project_id: self.project.id.clone(),
            node_id: node_id.to_string(),
            kind,
            title: node.title.clone(),
            config: node.config.clone(),
            inputs: inputs.clone(),
            attempt,
            bot_id: None,
            account_id: None,
            prompt: None,
        })
    }

    /// Builds a `BotChat` dispatch for one bot: role card + output format + project brief +
    /// rolling summary + the node's `task` / `context` inputs. Shared by `BotChat` nodes and
    /// every `BotPool` worker.
    fn chat_request_for(
        &self,
        node_id: &str,
        title: &str,
        config: &Value,
        inputs: &BTreeMap<String, Value>,
        attempt: u32,
        bot: &Bot,
    ) -> NodeRequest {
        let task = inputs.get("task").map(value_to_text).unwrap_or_default();
        let context = inputs.get("context").map(value_to_text).unwrap_or_default();
        let artifacts: Vec<String> = if context.trim().is_empty() {
            Vec::new()
        } else {
            vec![context]
        };
        let title = if title.trim().is_empty() { "任务" } else { title };
        let prompt = assemble_prompt(&PromptCtx {
            role_card: &bot.role_card,
            output_format: &bot.output_format,
            private_memory: &bot.private_memory,
            brief: &self.project.brief,
            rolling_summary: &self.project.rolling_summary,
            artifacts: &artifacts,
            task_title: title,
            task_brief: &task,
        });
        NodeRequest {
            project_id: self.project.id.clone(),
            node_id: node_id.to_string(),
            kind: NodeKind::BotChat,
            title: title.to_string(),
            config: config.clone(),
            inputs: inputs.clone(),
            attempt,
            bot_id: Some(bot.id.clone()),
            account_id: Some(bot.account_id.clone()),
            prompt: Some(prompt),
        }
    }

    fn finalize_output(
        &mut self,
        node_id: &str,
        kind: NodeKind,
        attempt: u32,
        out: NodeOutput,
    ) -> Result<Value, String> {
        match kind {
            NodeKind::BotChat => self.finalize_reply(node_id, None, attempt, out),
            _ => Ok(out.value),
        }
    }

    /// Parses one bot reply, writes its raw text to an artifact and returns the `BotChat` output
    /// value (`{ out, raw, status, files, diff }`). `tag` (the worker bot id) selects the
    /// `{node}-{tag}-{attempt}.md` artifact name used by `bot_pool` fan-out.
    fn finalize_reply(
        &mut self,
        node_id: &str,
        tag: Option<&str>,
        attempt: u32,
        out: NodeOutput,
    ) -> Result<Value, String> {
        let raw = out
            .raw
            .clone()
            .or_else(|| out.value.get("out").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_default();
        let contract = out
            .contract
            .clone()
            .unwrap_or_else(|| parse_output_contract(&raw));
        if self.persist && !contract.raw.trim().is_empty() {
            let path = match tag {
                Some(t) => {
                    self.store
                        .write_artifact_tagged(&self.project.id, node_id, t, attempt, &contract.raw)
                }
                None => {
                    self.store
                        .write_artifact(&self.project.id, node_id, attempt, &contract.raw)
                }
            }
            .map_err(|e| e.to_string())?;
            self.record_event(
                "node.artifact",
                Some(node_id.to_string()),
                Some(path.to_string_lossy().to_string()),
            )?;
        }
        Ok(json!({
            "out": contract.body,
            "raw": contract.raw,
            "status": contract.status,
            "files": contract.files,
            "diff": contract.diff,
        }))
    }

    fn record_event(
        &mut self,
        kind: &str,
        node_id: Option<String>,
        text: Option<String>,
    ) -> Result<(), String> {
        self.record_event_bot(kind, node_id, None, text)
    }

    fn record_event_bot(
        &mut self,
        kind: &str,
        node_id: Option<String>,
        bot_id: Option<String>,
        text: Option<String>,
    ) -> Result<(), String> {
        if !self.persist {
            // a nested `Subgraph` executor evaluates the child graph in memory only: its events
            // must not be appended to the child project's events.jsonl
            return Ok(());
        }
        self.event_writes += 1;
        if self.event_fail_at == Some(self.event_writes) {
            // test seam: fail this one append, then behave normally
            self.event_fail_at = None;
            return Err("injected event write failure".into());
        }
        self.event_seq += 1;
        let ev = ProjectEvent {
            id: format!("ev-{}-{}", self.project.id, self.event_seq),
            project_id: self.project.id.clone(),
            ts: self.now,
            kind: kind.to_string(),
            task_id: node_id,
            bot_id,
            text,
        };
        self.store
            .append_event(&self.project.id, &ev)
            .map_err(|e| e.to_string())
    }

    fn sync_project(&mut self) {
        self.project.dispatches = self.state.dispatches;
        self.project.updated_at = self.now;
        self.project.status = if self.state.failed {
            ProjectStatus::Failed
        } else if self.state.cancelled {
            ProjectStatus::Cancelled
        } else if self.state.completed {
            ProjectStatus::Completed
        } else if self.state.paused {
            ProjectStatus::Paused
        } else if self.state.started {
            ProjectStatus::Running
        } else {
            ProjectStatus::Idle
        };
        if self.state.completed && self.project.completed_at.is_none() {
            self.project.completed_at = Some(self.now);
        }
    }
}

/// One-pass template fill: scans `template` left to right and substitutes the first matching
/// token at each position. A substituted value is never re-scanned, so an input that itself
/// contains `{{in}}` / `{{item}}` stays literal instead of being expanded a second time (chained
/// `str::replace` calls expanded whatever the earlier replacement had inserted).
fn fill_template(template: &str, tokens: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while !rest.is_empty() {
        match tokens
            .iter()
            .find(|(tok, _)| !tok.is_empty() && rest.starts_with(tok))
        {
            Some((tok, val)) => {
                out.push_str(val);
                rest = &rest[tok.len()..];
            }
            None => {
                let ch = rest.chars().next().unwrap();
                out.push(ch);
                rest = &rest[ch.len_utf8()..];
            }
        }
    }
    out
}

fn value_to_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Comparison key for `merge_vote`: full-width ASCII folded to half-width, lowercased, whitespace
/// runs collapsed to a single space, punctuation dropped. `"方案X"`, `" 方案x "`, `"方案X！"` and
/// `"方案Ｘ。"` all land in the same bucket, so the vote counts agreement rather than byte-equal
/// strings. The winner / tally still show the first-seen spelling.
fn normalize_vote(text: &str) -> String {
    let mut out = String::new();
    let mut pending_space = false;
    for ch in text.chars() {
        let c = fold_width(ch);
        if c.is_whitespace() {
            pending_space = !out.is_empty();
            continue;
        }
        if c.is_ascii_punctuation() || is_cjk_punctuation(c) {
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        for lc in c.to_lowercase() {
            out.push(lc);
        }
    }
    out
}

fn fold_width(c: char) -> char {
    match c as u32 {
        0x3000 => ' ',
        0xFF01..=0xFF5E => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
        _ => c,
    }
}

fn is_cjk_punctuation(c: char) -> bool {
    matches!(
        c,
        '，' | '。'
            | '！'
            | '？'
            | '；'
            | '：'
            | '、'
            | '（'
            | '）'
            | '【'
            | '】'
            | '《'
            | '》'
            | '「'
            | '」'
            | '『'
            | '』'
            | '〈'
            | '〉'
            | '〔'
            | '〕'
            | '“'
            | '”'
            | '‘'
            | '’'
            | '…'
            | '—'
            | '·'
            | '～'
    )
}

/// Reads `field` out of a JSON value: an exact top-level key wins, otherwise a dotted path
/// (`data.verdict`) walks nested objects; a missing / non-object segment yields `None`.
fn lookup_field<'a>(v: &'a Value, field: &str) -> Option<&'a Value> {
    if let Some(hit) = v.get(field) {
        return Some(hit);
    }
    let mut cur = v;
    for seg in field.split('.') {
        if seg.is_empty() {
            return None;
        }
        cur = cur.get(seg)?;
    }
    Some(cur)
}

/// First run of ASCII digits in a judge reply, accepted when it is a 1-based candidate number
/// (`1..=n`). `"2"` -> 2, `"方案2更好"` -> 2, `"0"` / `"9"` / `"没有"` -> None.
fn parse_choice(body: &str, n: usize) -> Option<usize> {
    let mut num: Option<usize> = None;
    for c in body.chars() {
        if let Some(d) = c.to_digit(10) {
            num = Some(num.unwrap_or(0).saturating_mul(10).saturating_add(d as usize));
        } else if num.is_some() {
            break;
        }
    }
    match num {
        Some(k) if (1..=n).contains(&k) => Some(k),
        _ => None,
    }
}

/// Merges a driver snapshot into the executor's task row: the executor keeps its own `task_id`
/// and the request fields (prompt / duration / aspect), the driver supplies the live state.
fn absorb_video(task: &mut VideoTask, snap: VideoTask) {
    task.status = snap.status;
    task.progress = snap.progress.min(100);
    if snap.remote_id.is_some() {
        task.remote_id = snap.remote_id;
    }
    if snap.url.is_some() {
        task.url = snap.url;
    }
    if snap.width > 0 {
        task.width = snap.width;
    }
    if snap.height > 0 {
        task.height = snap.height;
    }
    if snap.duration_ms > 0 {
        task.duration_ms = snap.duration_ms;
    }
    if snap.error.is_some() {
        task.error = snap.error;
    }
    for w in snap.warnings {
        if !task.warnings.contains(&w) {
            task.warnings.push(w);
        }
    }
}

/// Persists one task row (no-op for a nested `Subgraph` executor, which never writes files).
fn save_video_task(
    store: &Store,
    persist: bool,
    project_id: &str,
    task: &VideoTask,
) -> Result<(), NodeFail> {
    if !persist {
        return Ok(());
    }
    VideoTaskStore::new(store.clone(), project_id)
        .put(task)
        .map_err(|e| NodeFail::retryable(format!("video task table write failed: {e}")))
}

/// `video_compose.clips` port: a JSON array of clip names / paths (strings or `{file|path}`
/// objects), or a single `{ file }` object (the `video` output of a `video_generate` node).
fn compose_clips(v: &Value) -> Result<Vec<String>, String> {
    let name_of = |o: &serde_json::Map<String, Value>| -> Result<String, String> {
        let name = o
            .get("file")
            .or_else(|| o.get("path"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if name.trim().is_empty() {
            return Err(format!("clip object needs a `file` or `path` string: {o:?}"));
        }
        Ok(name.trim().to_string())
    };
    let arr = match v {
        Value::Null => return Ok(Vec::new()),
        Value::Array(a) => a.clone(),
        Value::Object(o) => {
            if o.get("file").is_some() || o.get("path").is_some() {
                return Ok(vec![name_of(o)?]);
            }
            return Err(format!("clips must be a JSON array or a {{file}} object, got {v}"));
        }
        // a single clip name straight from an `InputText` / `file` port, or JSON text (a
        // `Transform` node emits text, not a parsed array)
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                return Ok(Vec::new());
            }
            if t.starts_with('[') || t.starts_with('{') {
                if let Ok(parsed) = serde_json::from_str::<Value>(t) {
                    if parsed.is_array() || parsed.is_object() {
                        return compose_clips(&parsed);
                    }
                }
            }
            return Ok(vec![t.to_string()]);
        }
        other => return Err(format!("clips must be a JSON array, got {other}")),
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in &arr {
        match item {
            Value::String(s) if !s.trim().is_empty() => out.push(s.trim().to_string()),
            Value::Object(o) => out.push(name_of(o)?),
            other => return Err(format!("clip must be a string or {{file}} object, got {other}")),
        }
    }
    Ok(out)
}

/// `false` for a `bot_pool` / `group_chat` that lost turns: that output is degraded, not
/// deterministic, so it must not be cached (a rerun has to retry the missing bot instead of
/// replaying the partial result). P8.36: a video node is only cacheable once the video is
/// `completed` — a failed / cancelled / interrupted task has to be resubmitted on a rerun.
fn cacheable(kind: NodeKind, value: &Value) -> bool {
    if kind == NodeKind::VideoGenerate || kind == NodeKind::VideoCompose {
        return value.get("status").and_then(Value::as_str) == Some("completed");
    }
    if kind != NodeKind::BotPool && kind != NodeKind::GroupChat {
        return true;
    }
    value.get("failed").and_then(Value::as_u64).unwrap_or(0) == 0
}

/// How many candidates arrived on the `candidates` port (for clearer merge error messages).
fn candidate_count(v: Option<&Value>) -> usize {
    match v {
        Some(Value::Array(a)) => a.len(),
        Some(Value::Object(o)) => match o.get("candidates") {
            Some(Value::Array(a)) => a.len(),
            _ => 1,
        },
        Some(Value::Null) | None => 0,
        Some(_) => 1,
    }
}

/// Reads the `candidates` port of a merge node into `(botId, text)` pairs.
///
/// Accepts the `bot_pool` output shape (array of `{ botId, status, text }`), an object carrying
/// a `candidates` array, plain strings, or a single candidate object. `status = failed` entries
/// and empty texts are dropped, so a partially failed pool still merges the replies that landed.
fn candidate_texts(v: Option<&Value>) -> Vec<(String, String)> {
    let items: Vec<Value> = match v {
        Some(Value::Array(a)) => a.clone(),
        Some(Value::Object(o)) => match o.get("candidates") {
            Some(Value::Array(a)) => a.clone(),
            _ => vec![Value::Object(o.clone())],
        },
        Some(Value::String(s)) => vec![Value::String(s.clone())],
        _ => Vec::new(),
    };
    let mut out = Vec::new();
    for item in items {
        match item {
            Value::String(s) => {
                if !s.trim().is_empty() {
                    out.push((String::new(), s));
                }
            }
            Value::Object(o) => {
                if o.get("status").and_then(Value::as_str) == Some("failed") {
                    continue;
                }
                let text = o
                    .get("text")
                    .or_else(|| o.get("out"))
                    .map(value_to_text)
                    .unwrap_or_default();
                if text.trim().is_empty() {
                    continue;
                }
                let bot = o
                    .get("botId")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                out.push((bot, text));
            }
            _ => {}
        }
    }
    out
}

/// Splits a `merge_judge` criteria string into lowercased keywords
/// (whitespace, `,`/`，`, `;`/`；`, `、`, `|`, `/`).
fn split_keywords(criteria: &str) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for part in criteria.split(|c: char| {
        c.is_whitespace() || matches!(c, ',' | '，' | ';' | '；' | '、' | '|' | '/')
    }) {
        let k = part.trim().to_lowercase();
        // F11: single-character keywords match almost every reply as a substring; drop them
        if k.chars().count() >= 2 && !keys.contains(&k) {
            keys.push(k);
        }
    }
    keys
}

// ---------------------------------------------------------------------------
// P8.35: group_chat helpers (transcript rendering, VERDICT / DELEGATE / mention parsing)
// ---------------------------------------------------------------------------

/// Renders the group-chat transcript: one `## 第N轮 · 名字（角色）…` block per turn. Used both as
/// the prompt's upstream slot (tail-capped so the newest turns survive `assemble_prompt`'s own
/// head truncation) and as the node's `out` text (uncapped: `max_chars = usize::MAX`).
fn render_group_transcript(transcript: &[Value], max_chars: usize) -> String {
    let mut parts: Vec<String> = Vec::with_capacity(transcript.len());
    for t in transcript {
        let round = t.get("round").and_then(Value::as_u64).unwrap_or(1);
        let name = t.get("name").and_then(Value::as_str).unwrap_or("");
        let role = t.get("role").and_then(Value::as_str).unwrap_or("");
        let kind = t.get("kind").and_then(Value::as_str).unwrap_or("work");
        let status = t.get("status").and_then(Value::as_str).unwrap_or("done");
        let mut head = format!("## 第{round}轮 · {name}（{role}）");
        match kind {
            "review" => {
                head.push_str(" · 审核");
                if let Some(v) = t.get("verdict").and_then(Value::as_str) {
                    head.push_str(&format!(" · VERDICT: {v}"));
                }
            }
            "delegate" => {
                head.push_str(&format!(
                    " · 委派自 {}",
                    t.get("delegatedBy").and_then(Value::as_str).unwrap_or("")
                ));
            }
            _ => {}
        }
        let body = if status == "failed" {
            head.push_str(" · 失败");
            format!(
                "（未回复：{}）",
                t.get("error").and_then(Value::as_str).unwrap_or("")
            )
        } else {
            t.get("text").and_then(Value::as_str).unwrap_or("").to_string()
        };
        parts.push(format!("{head}\n{body}"));
    }
    tail_chars(&parts.join("\n\n"), max_chars)
}

/// Keeps the last `max` chars of `s` (with a visible marker when something was cut). The
/// transcript prompt slot needs the *newest* turns; `truncate_chars` keeps the head instead.
fn tail_chars(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        return s.to_string();
    }
    let skip = n - max;
    let cut: String = s.chars().skip(skip).collect();
    format!("…（前文省略 {skip} 字）\n{cut}")
}

/// `Some(rest)` when `s` starts with `prefix` ignoring ASCII case. The prefix is ASCII, so a
/// match can never split a multi-byte UTF-8 char.
fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len() && s.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes()) {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

/// Leading decoration a chat bot may put in front of a control line (`- `, `**`, `> `, `### `).
fn strip_line_decor(line: &str) -> &str {
    line.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '*' | '`' | '>' | '-' | '#'))
}

/// Last `VERDICT:` line of a reviewer reply → `("pass" | "rework" | "none", reason)`.
/// `VERDICT: PASS` / `VERDICT: REWORK | <reason>`; case-insensitive, full-width colon and the
/// Chinese aliases 通过 / 打回 / 返工 accepted. A line with an unknown verdict word is ignored
/// (the last *recognised* verdict wins).
fn parse_verdict(text: &str) -> (&'static str, String) {
    let mut out: (&'static str, String) = ("none", String::new());
    for line in text.lines() {
        let l = strip_line_decor(line.trim_end());
        let Some(rest) = strip_prefix_ci(l, "verdict") else {
            continue;
        };
        let rest = rest.trim_start_matches(|c: char| {
            c.is_whitespace() || matches!(c, ':' | '：' | '*' | '`' | '|' | '｜')
        });
        let token: String = rest
            .chars()
            .take_while(|c| {
                !c.is_whitespace()
                    && !matches!(
                        c,
                        '|' | '｜' | ',' | '，' | ';' | '；' | ':' | '：' | '*' | '`' | '。' | '！' | '!' | '.'
                    )
            })
            .collect();
        let after: String = rest.chars().skip(token.chars().count()).collect();
        let key = token.to_lowercase();
        let reason = after
            .trim_start_matches(|c: char| {
                c.is_whitespace() || matches!(c, '|' | '｜' | ':' | '：' | '-' | '*' | '`' | '—')
            })
            .trim()
            .to_string();
        match key.as_str() {
            "pass" | "ok" | "通过" => out = ("pass", String::new()),
            "rework" | "revise" | "打回" | "返工" => out = ("rework", reason),
            _ => {}
        }
    }
    out
}

/// Last `DELEGATE: <botId|name> | <task>` line of a member reply → `(target, task)`.
fn parse_delegate(text: &str) -> Option<(String, String)> {
    let mut out: Option<(String, String)> = None;
    for line in text.lines() {
        let l = strip_line_decor(line.trim_end());
        let Some(rest) = strip_prefix_ci(l, "delegate") else {
            continue;
        };
        let rest = rest
            .trim_start_matches(|c: char| c.is_whitespace() || matches!(c, ':' | '：' | '*' | '`'));
        let mut parts = rest.splitn(2, |c: char| matches!(c, '|' | '｜' | ':' | '：'));
        let target = parts
            .next()
            .unwrap_or("")
            .trim()
            .trim_start_matches('@')
            .trim_matches(|c: char| matches!(c, '*' | '`'))
            .trim()
            .to_string();
        let task = parts.next().unwrap_or("").trim().to_string();
        if !target.is_empty() && !task.is_empty() {
            out = Some((target, task));
        }
    }
    out
}

/// Resolves a member named by a mention / `NEXT:` word: exact member id, or the longest member
/// name the word starts with. The speaker itself never matches.
fn member_by_name(word: &str, speaker: &str, member_ids: &[String], bots: &[Bot]) -> Option<String> {
    if word.is_empty() {
        return None;
    }
    for id in member_ids {
        if id == speaker {
            continue;
        }
        if word == *id {
            return Some(id.clone());
        }
    }
    let mut best: Option<(usize, String)> = None;
    for id in member_ids {
        if id == speaker {
            continue;
        }
        let name = bots
            .iter()
            .find(|b| &b.id == id)
            .map(|b| b.name.trim().to_string())
            .unwrap_or_default();
        if !name.is_empty() && word.starts_with(&name) {
            let n = name.chars().count();
            if best.as_ref().map(|(len, _)| n > *len).unwrap_or(true) {
                best = Some((n, id.clone()));
            }
        }
    }
    best.map(|(_, id)| id)
}

/// First `@mention` of another member in a reply (`@策划` / `@bot-1a2…`), matched by member name
/// or member id. Returns the member id.
fn mention_target(text: &str, speaker: &str, member_ids: &[String], bots: &[Bot]) -> Option<String> {
    for (i, _) in text.match_indices('@') {
        let rest = &text[i + 1..];
        let word: String = rest
            .chars()
            .take_while(|c| {
                !c.is_whitespace()
                    && !matches!(
                        c,
                        '，' | '。'
                            | ','
                            | '.'
                            | ':'
                            | '：'
                            | '；'
                            | ';'
                            | '!'
                            | '！'
                            | '?'
                            | '？'
                            | ')'
                            | '）'
                            | '('
                            | '（'
                            | ']'
                            | '】'
                            | '、'
                            | '|'
                            | '｜'
                    )
            })
            .collect();
        if let Some(id) = member_by_name(&word, speaker, member_ids, bots) {
            return Some(id);
        }
    }
    None
}

/// Last `NEXT: <member>` line of a lead's reply (lead mode). Same matching rules as a mention.
fn next_line_target(text: &str, speaker: &str, member_ids: &[String], bots: &[Bot]) -> Option<String> {
    let mut out: Option<String> = None;
    for line in text.lines() {
        let l = strip_line_decor(line.trim_end());
        let Some(rest) = strip_prefix_ci(l, "next") else {
            continue;
        };
        let rest = rest
            .trim_start_matches(|c: char| c.is_whitespace() || matches!(c, ':' | '：' | '*' | '`' | '|' | '｜'))
            .trim()
            .trim_start_matches('@');
        let word: String = rest
            .chars()
            .take_while(|c| {
                !c.is_whitespace()
                    && !matches!(
                        c,
                        '，' | '。' | ',' | '.' | ':' | '：' | '；' | ';' | '!' | '！' | '?' | '？' | '|' | '｜' | ')' | '）'
                    )
            })
            .collect();
        if let Some(id) = member_by_name(&word, speaker, member_ids, bots) {
            out = Some(id);
        }
    }
    out
}

/// Per-turn task brief for a `group_chat` member: the node's task, its own part in the round,
/// the rework note when a reviewer sent the group back, and the optional routing / delegation
/// control lines (work turns only — the reviewer gets the `VERDICT:` instruction instead).
fn group_turn_task(task: &str, bot: &Bot, is_review: bool, round: u32, reworks: u32) -> String {
    let mut out = String::new();
    let base = task.trim();
    if !base.is_empty() {
        out.push_str(base);
        out.push_str("\n\n");
    }
    out.push_str(&format!("[群聊 · 第 {round} 轮] 你是群成员「{}」。", bot.name));
    if reworks > 0 {
        out.push_str("上一轮审核打了回来，请按群聊记录里的审核意见修改你的部分。");
    }
    if is_review {
        out.push_str(
            "本轮由你审核：逐条检查其他成员的产出（改动的事实 / 新增的细节 / 漏掉的指令 / 回归），\n\
             最后单独一行给出结论：\n\
             VERDICT: PASS\n\
             或\n\
             VERDICT: REWORK | <具体修改点>",
        );
    } else {
        out.push_str("只输出你这一棒的产出，不要重复别人的内容。");
        out.push_str("\n如需指定下一位发言者，可写 @成员名。");
        out.push_str("\n如需群外 Bot 帮忙，另起一行写 DELEGATE: <Bot 名或 ID> | <任务>（可选）。");
    }
    out
}
