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
use musedesk_core::contract::{parse_output_contract, OutputContract};
use musedesk_core::domain::{Bot, Id, NodeKind, Project, ProjectEvent, ProjectStatus};
use musedesk_core::graph::{reduce_graph, Command, GraphInput, GraphState};
use musedesk_core::prompt::{assemble_prompt, PromptCtx};
use musedesk_core::store::{atomic_write, Store};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;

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

/// `false` for a `bot_pool` that lost workers: that output is degraded, not deterministic, so it
/// must not be cached (a rerun has to retry the missing bot instead of replaying the partial result).
fn cacheable(kind: NodeKind, value: &Value) -> bool {
    if kind != NodeKind::BotPool {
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
