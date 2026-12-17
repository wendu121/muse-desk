//! Graph executor: drives `musedesk_core::graph::reduce_graph` against real work.
//!
//! The reducer is pure and returns `Command`s; this module executes them:
//! - `EmitEvent`  -> appended to `projects/<id>/events.jsonl`
//! - `Notify`     -> collected in `Executor::notifications`
//! - `AwaitHuman` -> nothing to do (state is already `WaitingHuman`)
//! - `RunNode`    -> cache lookup -> `NodeCached`; otherwise `NodeRunner::run` -> `NodeCompleted`
//!   or `NodeFailed` (the reducer decides retry vs. fail and may queue follow-up commands)
//!
//! Pure node kinds (`InputText`, `OutputFile`) are evaluated here without a runner; `BotChat`
//! builds the layered prompt via `assemble_prompt` and hands it to the runner, then parses the
//! `## ARTIFACT` contract from the reply.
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
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;

fn input_now(input: &GraphInput) -> i64 {
    match input {
        GraphInput::Start { now }
        | GraphInput::Pause { now }
        | GraphInput::Resume { now }
        | GraphInput::Tick { now }
        | GraphInput::NodeCompleted { now, .. }
        | GraphInput::NodeCached { now, .. }
        | GraphInput::NodeFailed { now, .. }
        | GraphInput::HumanDecision { now, .. } => *now,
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
}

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
        }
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
        st.max_dispatches = project.max_dispatches;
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
        self.store
            .save_project(&self.project)
            .map_err(|e| e.to_string())?;
        self.save_state();
        self.save_cache();
        Ok(())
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

        // 2. pure nodes (no runner)
        if matches!(kind, NodeKind::InputText | NodeKind::OutputFile) {
            let outcome = self.run_pure(node_id, kind, inputs, attempt);
            let (st, follow) = match outcome {
                Ok(value) => {
                    self.cache.insert(cache_key, value.clone());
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
                        error: err,
                        now: self.now,
                    },
                ),
            };
            self.state = st;
            return self.chain(follow, runner);
        }

        // 3. everything else goes through the runner
        let outcome = match self.build_request(node_id, kind, inputs, attempt) {
            Ok(req) => runner.run(&req),
            Err(e) => Err(e),
        };

        let (st, follow) = match outcome {
            Ok(out) => match self.finalize_output(node_id, kind, attempt, out) {
                Ok(value) => {
                    self.cache.insert(cache_key, value.clone());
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
                        error: err,
                        now: self.now,
                    },
                ),
            },
            Err(err) => reduce_graph(
                &self.project.graph,
                &self.state,
                &GraphInput::NodeFailed {
                    node_id: node_id.to_string(),
                    error: err,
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
                    // depth-first: nested reduce results are chained inside run_node
                    self.run_node(&node_id, kind, &inputs, cache_key, attempt, runner)?;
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
    ) -> Result<Value, String> {
        let node = self
            .project
            .graph
            .nodes
            .iter()
            .find(|n| n.id == node_id)
            .ok_or_else(|| format!("unknown node: {node_id}"))?;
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
                if !text.trim().is_empty() {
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
            other => Err(format!("node kind not handled by run_pure: {other:?}")),
        }
    }

    fn build_request(
        &self,
        node_id: &str,
        kind: NodeKind,
        inputs: &BTreeMap<String, Value>,
        attempt: u32,
    ) -> Result<NodeRequest, String> {
        let node = self
            .project
            .graph
            .nodes
            .iter()
            .find(|n| n.id == node_id)
            .ok_or_else(|| format!("unknown node: {node_id}"))?;

        let mut bot_id = None;
        let mut account_id = None;
        let mut prompt = None;

        match kind {
            NodeKind::BotChat => {
                let bid = node
                    .config
                    .get("botId")
                    .or_else(|| node.config.get("bot_id"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| format!("node {node_id}: config.botId is required"))?;
                let bot = self
                    .bots
                    .iter()
                    .find(|b| b.id == bid)
                    .ok_or_else(|| format!("node {node_id}: unknown bot {bid}"))?;
                if !bot.enabled {
                    return Err(format!("node {node_id}: bot {bid} is disabled"));
                }

                let task = inputs
                    .get("task")
                    .map(value_to_text)
                    .unwrap_or_default();
                let context = inputs.get("context").map(value_to_text).unwrap_or_default();
                let artifacts: Vec<String> = if context.trim().is_empty() {
                    Vec::new()
                } else {
                    vec![context]
                };
                let title = if node.title.trim().is_empty() {
                    "任务"
                } else {
                    node.title.as_str()
                };
                let p = assemble_prompt(&PromptCtx {
                    role_card: &bot.role_card,
                    output_format: &bot.output_format,
                    private_memory: &bot.private_memory,
                    brief: &self.project.brief,
                    rolling_summary: &self.project.rolling_summary,
                    artifacts: &artifacts,
                    task_title: title,
                    task_brief: &task,
                });
                bot_id = Some(bot.id.clone());
                account_id = Some(bot.account_id.clone());
                prompt = Some(p);
            }
            _ => {}
        }

        Ok(NodeRequest {
            project_id: self.project.id.clone(),
            node_id: node_id.to_string(),
            kind,
            title: node.title.clone(),
            config: node.config.clone(),
            inputs: inputs.clone(),
            attempt,
            bot_id,
            account_id,
            prompt,
        })
    }

    fn finalize_output(
        &mut self,
        node_id: &str,
        kind: NodeKind,
        attempt: u32,
        out: NodeOutput,
    ) -> Result<Value, String> {
        match kind {
            NodeKind::BotChat => {
                let raw = out
                    .raw
                    .clone()
                    .or_else(|| out.value.get("out").and_then(Value::as_str).map(str::to_string))
                    .unwrap_or_default();
                let contract = out
                    .contract
                    .clone()
                    .unwrap_or_else(|| parse_output_contract(&raw));
                if !contract.raw.trim().is_empty() {
                    let path = self
                        .store
                        .write_artifact(&self.project.id, node_id, attempt, &contract.raw)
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
            _ => Ok(out.value),
        }
    }

    fn record_event(
        &mut self,
        kind: &str,
        node_id: Option<String>,
        text: Option<String>,
    ) -> Result<(), String> {
        self.event_seq += 1;
        let ev = ProjectEvent {
            id: format!("ev-{}-{}", self.project.id, self.event_seq),
            project_id: self.project.id.clone(),
            ts: self.now,
            kind: kind.to_string(),
            task_id: node_id,
            bot_id: None,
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

fn value_to_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}
