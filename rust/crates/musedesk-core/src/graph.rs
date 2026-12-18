use crate::domain::{node_ports, Graph, Id, Node, NodeKind, PortRef, PortType};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphError {
    EmptyGraph,
    DuplicateNode(Id),
    UnknownNode(Id),
    UnknownPort { node: Id, port: String },
    WrongPortDirection { node: Id, port: String },
    PortTypeMismatch { from: String, to: String },
    Cycle,
}

impl std::fmt::Display for GraphError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GraphError::EmptyGraph => write!(f, "graph has no nodes"),
            GraphError::DuplicateNode(id) => write!(f, "duplicate node id: {id}"),
            GraphError::UnknownNode(id) => write!(f, "unknown node: {id}"),
            GraphError::UnknownPort { node, port } => write!(f, "unknown port {node}.{port}"),
            GraphError::WrongPortDirection { node, port } => {
                write!(f, "port {node}.{port} is used in the wrong direction")
            }
            GraphError::PortTypeMismatch { from, to } => {
                write!(f, "port type mismatch: {from} -> {to}")
            }
            GraphError::Cycle => write!(f, "graph contains a cycle"),
        }
    }
}

impl std::error::Error for GraphError {}

fn find_node<'a>(graph: &'a Graph, id: &str) -> Result<&'a Node, GraphError> {
    graph
        .nodes
        .iter()
        .find(|n| n.id == id)
        .ok_or_else(|| GraphError::UnknownNode(id.to_string()))
}

fn check_output_port(graph: &Graph, p: &PortRef) -> Result<(), GraphError> {
    let node = find_node(graph, &p.node)?;
    let (_, outs) = node_ports(node.kind);
    if outs.iter().any(|(name, _)| *name == p.port) {
        Ok(())
    } else {
        let (ins, _) = node_ports(node.kind);
        if ins.iter().any(|(name, _)| *name == p.port) {
            Err(GraphError::WrongPortDirection {
                node: p.node.clone(),
                port: p.port.clone(),
            })
        } else {
            Err(GraphError::UnknownPort {
                node: p.node.clone(),
                port: p.port.clone(),
            })
        }
    }
}

fn check_input_port(graph: &Graph, p: &PortRef) -> Result<(), GraphError> {
    let node = find_node(graph, &p.node)?;
    let (ins, _) = node_ports(node.kind);
    if ins.iter().any(|(name, _)| *name == p.port) {
        Ok(())
    } else {
        let (_, outs) = node_ports(node.kind);
        if outs.iter().any(|(name, _)| *name == p.port) {
            Err(GraphError::WrongPortDirection {
                node: p.node.clone(),
                port: p.port.clone(),
            })
        } else {
            Err(GraphError::UnknownPort {
                node: p.node.clone(),
                port: p.port.clone(),
            })
        }
    }
}

pub fn port_type(graph: &Graph, p: &PortRef) -> Option<PortType> {
    let node = find_node(graph, &p.node).ok()?;
    let (ins, outs) = node_ports(node.kind);
    ins.iter()
        .chain(outs.iter())
        .find(|(name, _)| *name == p.port)
        .map(|(_, t)| *t)
}

/// Validates ids, ports, port types, edge direction and acyclicity.
pub fn validate(graph: &Graph) -> Result<(), GraphError> {
    if graph.nodes.is_empty() {
        return Err(GraphError::EmptyGraph);
    }
    let mut ids: BTreeSet<&str> = BTreeSet::new();
    for n in &graph.nodes {
        if !ids.insert(n.id.as_str()) {
            return Err(GraphError::DuplicateNode(n.id.clone()));
        }
    }
    for e in &graph.edges {
        check_output_port(graph, &e.from)?;
        check_input_port(graph, &e.to)?;
        let from_ty = port_type(graph, &e.from).unwrap();
        let to_ty = port_type(graph, &e.to).unwrap();
        if from_ty != to_ty && from_ty != PortType::Any && to_ty != PortType::Any {
            return Err(GraphError::PortTypeMismatch {
                from: format!("{}.{}", e.from.node, e.from.port),
                to: format!("{}.{}", e.to.node, e.to.port),
            });
        }
    }
    topo_order(graph).map(|_| ())
}

/// Deterministic topological order (ties broken by declaration order in `graph.nodes`).
pub fn topo_order(graph: &Graph) -> Result<Vec<Id>, GraphError> {
    let order_idx: BTreeMap<&str, usize> = graph
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id.as_str(), i))
        .collect();
    let mut indeg: BTreeMap<&str, usize> = graph.nodes.iter().map(|n| (n.id.as_str(), 0)).collect();
    let mut adj: BTreeMap<&str, Vec<&str>> = BTreeMap::new();

    for e in &graph.edges {
        if !order_idx.contains_key(e.from.node.as_str()) {
            return Err(GraphError::UnknownNode(e.from.node.clone()));
        }
        if !order_idx.contains_key(e.to.node.as_str()) {
            return Err(GraphError::UnknownNode(e.to.node.clone()));
        }
        adj.entry(e.from.node.as_str())
            .or_default()
            .push(e.to.node.as_str());
        if let Some(d) = indeg.get_mut(e.to.node.as_str()) {
            *d += 1;
        }
    }

    let mut ready: Vec<&str> = graph
        .nodes
        .iter()
        .filter(|n| indeg[n.id.as_str()] == 0)
        .map(|n| n.id.as_str())
        .collect();
    ready.sort_by_key(|id| order_idx[id]);

    let mut out: Vec<Id> = Vec::with_capacity(graph.nodes.len());
    while !ready.is_empty() {
        let node = ready.remove(0);
        out.push(node.to_string());
        if let Some(next) = adj.get(node) {
            for &m in next {
                let d = indeg.get_mut(m).unwrap();
                *d -= 1;
                if *d == 0 {
                    ready.push(m);
                }
            }
        }
        ready.sort_by_key(|id| order_idx[id]);
    }

    if out.len() != graph.nodes.len() {
        return Err(GraphError::Cycle);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Runtime state
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NodeState {
    Idle,
    Queued,
    Running,
    Done,
    Failed,
    Skipped,
    WaitingHuman,
    /// Stopped by `GraphInput::Cancel` before it finished (it was idle, queued, running or
    /// waiting for a human). Terminal: a cancelled node never becomes `Done` — a late
    /// `NodeCompleted` / `NodeFailed` for it is ignored.
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NodeRun {
    pub node_id: Id,
    pub state: NodeState,
    pub attempt: u32,
    pub max_attempts: u32,
    pub output: Option<Value>,
    pub inputs: BTreeMap<String, Value>,
    pub cache_key: Option<u64>,
    pub error: Option<String>,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
}

impl NodeRun {
    pub fn new(id: &str) -> Self {
        Self {
            node_id: id.to_string(),
            state: NodeState::Idle,
            attempt: 0,
            max_attempts: 2,
            output: None,
            inputs: BTreeMap::new(),
            cache_key: None,
            error: None,
            started_at: None,
            finished_at: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GraphState {
    pub project_id: Id,
    pub runs: BTreeMap<Id, NodeRun>,
    pub dispatches: u32,
    pub max_dispatches: u32,
    /// Size of one dispatch-budget window (`project.max_dispatches` at creation). A `Resume`
    /// after budget exhaustion grants one more window of this size, so a paused project can
    /// always make progress again (the cap never decreases on its own).
    #[serde(default)]
    pub budget_window: u32,
    /// Hash/salt of the member role cards; changing any role card invalidates the cache.
    pub role_salt: String,
    pub started: bool,
    pub paused: bool,
    pub completed: bool,
    pub failed: bool,
    /// Set by `GraphInput::Cancel`: the run was stopped by the user. Terminal — `Start`,
    /// `Pause` and `Resume` are no-ops afterwards, and `enqueue_ready` never dispatches again.
    #[serde(default)]
    pub cancelled: bool,
    pub updated_at: i64,
}

impl GraphState {
    pub fn new(project_id: &str, graph: &Graph, max_dispatches: u32, role_salt: &str) -> Self {
        let runs = graph
            .nodes
            .iter()
            .map(|n| (n.id.clone(), NodeRun::new(&n.id)))
            .collect();
        Self {
            project_id: project_id.to_string(),
            runs,
            dispatches: 0,
            max_dispatches,
            budget_window: max_dispatches,
            role_salt: role_salt.to_string(),
            started: false,
            paused: false,
            completed: false,
            failed: false,
            cancelled: false,
            updated_at: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GraphInput {
    Start {
        now: i64,
    },
    Pause {
        now: i64,
    },
    /// Stop the run: every node that has not settled (`Idle` / `Queued` / `Running` /
    /// `WaitingHuman`) becomes `Cancelled` and the state becomes terminal. Idempotent.
    Cancel {
        now: i64,
    },
    Resume {
        now: i64,
    },
    Tick {
        now: i64,
    },
    NodeCompleted {
        node_id: Id,
        output: Value,
        now: i64,
    },
    NodeCached {
        node_id: Id,
        output: Value,
        now: i64,
    },
    NodeFailed {
        node_id: Id,
        error: String,
        /// R3: `false` marks a deterministic failure (bad node config such as a malformed
        /// `botIds`, or a pool with no runnable worker) — the reducer fails the node right away
        /// instead of spending a retry dispatch on an error that cannot change between attempts.
        #[serde(default = "default_retryable")]
        retryable: bool,
        now: i64,
    },
    HumanDecision {
        node_id: Id,
        approve: bool,
        #[serde(default)]
        note: Option<String>,
        now: i64,
    },
    /// A fan-out node (`BotPool`) already spent `extra` dispatches beyond the one the reducer
    /// counted when it emitted `RunNode`. Keeps the dispatch budget honest for multi-bot nodes.
    Fanout {
        node_id: Id,
        extra: u32,
        now: i64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Command {
    RunNode {
        node_id: Id,
        kind: NodeKind,
        inputs: BTreeMap<String, Value>,
        cache_key: u64,
        attempt: u32,
    },
    AwaitHuman {
        node_id: Id,
    },
    EmitEvent {
        kind: String,
        node_id: Option<Id>,
        text: Option<String>,
    },
    Notify {
        level: String,
        message: String,
    },
}

// ---------------------------------------------------------------------------
// Cache key (FNV-1a 64 over canonical JSON; no external hashing dep)
// ---------------------------------------------------------------------------

/// `NodeFailed` defaults to retryable so state/input payloads written before the `retryable`
/// field existed keep their old semantics.
fn default_retryable() -> bool {
    true
}

pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

pub fn cache_key(node: &Node, inputs: &BTreeMap<String, Value>, role_salt: &str) -> u64 {
    let payload = json!({
        "kind": node.kind,
        "config": node.config,
        "inputs": inputs,
        "roleSalt": role_salt,
    });
    fnv1a64(payload.to_string().as_bytes())
}

// ---------------------------------------------------------------------------
// Pure reducer
// ---------------------------------------------------------------------------

enum InputResolution {
    Ready(BTreeMap<String, Value>),
    Blocked,
    Skipped,
}

fn extract_port(output: &Value, port: &str) -> Option<Value> {
    match output {
        Value::Object(map) => map.get(port).cloned(),
        other => {
            if port == "out" {
                Some(other.clone())
            } else {
                None
            }
        }
    }
}

fn resolve_inputs(graph: &Graph, st: &GraphState, node_id: &str) -> InputResolution {
    let mut map: BTreeMap<String, Value> = BTreeMap::new();
    for e in graph.edges.iter().filter(|e| e.to.node == node_id) {
        let up = match st.runs.get(&e.from.node) {
            Some(u) => u,
            None => return InputResolution::Blocked,
        };
        match up.state {
            NodeState::Failed | NodeState::Skipped | NodeState::Cancelled => {
                return InputResolution::Skipped
            }
            NodeState::Done => {
                let out = up.output.clone().unwrap_or(Value::Null);
                match extract_port(&out, &e.from.port) {
                    Some(v) => {
                        map.insert(e.to.port.clone(), v);
                    }
                    // e.g. branch.if: the port that was not taken -> skip downstream
                    None => return InputResolution::Skipped,
                }
            }
            _ => return InputResolution::Blocked,
        }
    }
    InputResolution::Ready(map)
}

fn enqueue_ready(graph: &Graph, st: &mut GraphState, cmds: &mut Vec<Command>, now: i64) {
    if st.paused || st.completed || st.failed || st.cancelled {
        return;
    }
    let order = match topo_order(graph) {
        Ok(o) => o,
        Err(_) => return,
    };
    for id in order {
        let node = match graph.nodes.iter().find(|n| n.id == id) {
            Some(n) => n,
            None => continue,
        };
        if st.runs[&id].state != NodeState::Idle {
            continue;
        }
        match resolve_inputs(graph, st, &id) {
            InputResolution::Blocked => continue,
            InputResolution::Skipped => {
                if let Some(r) = st.runs.get_mut(&id) {
                    r.state = NodeState::Skipped;
                    r.finished_at = Some(now);
                }
                cmds.push(Command::EmitEvent {
                    kind: "node.skipped".into(),
                    node_id: Some(id.clone()),
                    text: None,
                });
            }
            InputResolution::Ready(inputs) => {
                if st.dispatches >= st.max_dispatches {
                    st.paused = true;
                    cmds.push(Command::EmitEvent {
                        kind: "project.budget_exhausted".into(),
                        node_id: None,
                        text: Some(format!("max_dispatches={} reached", st.max_dispatches)),
                    });
                    cmds.push(Command::Notify {
                        level: "error".into(),
                        message: "project dispatch budget exhausted; paused".into(),
                    });
                    return;
                }
                if node.kind == NodeKind::HumanGate {
                    let r = st.runs.get_mut(&id).unwrap();
                    r.state = NodeState::WaitingHuman;
                    r.inputs = inputs;
                    r.started_at = Some(now);
                    cmds.push(Command::AwaitHuman {
                        node_id: id.clone(),
                    });
                    cmds.push(Command::EmitEvent {
                        kind: "node.awaiting_human".into(),
                        node_id: Some(id.clone()),
                        text: None,
                    });
                } else {
                    let key = cache_key(node, &inputs, &st.role_salt);
                    let attempt = {
                        let r = st.runs.get_mut(&id).unwrap();
                        r.state = NodeState::Running;
                        r.inputs = inputs.clone();
                        r.cache_key = Some(key);
                        r.started_at = Some(now);
                        r.attempt += 1;
                        r.attempt
                    };
                    st.dispatches += 1;
                    // `node.dispatched` is queued *before* the RunNode so the event log reads
                    // dispatched -> (worker/artifact/completed) instead of the other way around
                    cmds.push(Command::EmitEvent {
                        kind: "node.dispatched".into(),
                        node_id: Some(id.clone()),
                        text: None,
                    });
                    cmds.push(Command::RunNode {
                        node_id: id.clone(),
                        kind: node.kind,
                        inputs,
                        cache_key: key,
                        attempt,
                    });
                }
            }
        }
    }
}

fn check_terminal(graph: &Graph, st: &mut GraphState, cmds: &mut Vec<Command>, now: i64) {
    if st.completed || st.failed || st.cancelled {
        return;
    }
    let any_active = st.runs.values().any(|r| {
        matches!(
            r.state,
            NodeState::Queued | NodeState::Running | NodeState::WaitingHuman
        )
    });
    if any_active {
        return;
    }
    let any_failed = st.runs.values().any(|r| r.state == NodeState::Failed);
    if any_failed {
        st.failed = true;
        st.updated_at = now;
        cmds.push(Command::EmitEvent {
            kind: "project.failed".into(),
            node_id: None,
            text: None,
        });
        cmds.push(Command::Notify {
            level: "error".into(),
            message: "project failed".into(),
        });
        return;
    }
    let any_idle = st.runs.values().any(|r| r.state == NodeState::Idle);
    if any_idle {
        return;
    }
    let sinks: Vec<&str> = graph
        .nodes
        .iter()
        .filter(|n| !graph.edges.iter().any(|e| e.from.node == n.id))
        .map(|n| n.id.as_str())
        .collect();
    // a sink on an untaken branch port is `Skipped`; that still counts as settled, otherwise a
    // graph with a branch_if would never reach `completed`
    let all_sinks_done = sinks
        .iter()
        .all(|s| matches!(st.runs[*s].state, NodeState::Done | NodeState::Skipped));
    if all_sinks_done {
        st.completed = true;
        st.updated_at = now;
        cmds.push(Command::EmitEvent {
            kind: "project.completed".into(),
            node_id: None,
            text: None,
        });
        cmds.push(Command::Notify {
            level: "success".into(),
            message: "project completed".into(),
        });
    }
}

/// Pure graph reducer. No clock, no I/O, no IPC — mirrors `activityMonitor.ts` style.
pub fn reduce_graph(graph: &Graph, state: &GraphState, input: &GraphInput) -> (GraphState, Vec<Command>) {
    let mut st = state.clone();
    let mut cmds: Vec<Command> = Vec::new();

    match input {
        GraphInput::Start { now } => {
            if st.started || st.cancelled {
                return (st, cmds);
            }
            st.started = true;
            st.updated_at = *now;
            cmds.push(Command::EmitEvent {
                kind: "project.started".into(),
                node_id: None,
                text: None,
            });
            enqueue_ready(graph, &mut st, &mut cmds, *now);
        }
        GraphInput::Pause { now } => {
            if st.cancelled || st.completed || st.failed {
                return (st, cmds);
            }
            st.paused = true;
            st.updated_at = *now;
            cmds.push(Command::EmitEvent {
                kind: "project.paused".into(),
                node_id: None,
                text: None,
            });
        }
        GraphInput::Cancel { now } => {
            // idempotent; a finished project has nothing left to stop
            if st.cancelled || st.completed || st.failed {
                return (st, cmds);
            }
            st.cancelled = true;
            st.paused = false;
            st.updated_at = *now;
            let mut stopped = 0usize;
            for r in st.runs.values_mut() {
                if matches!(
                    r.state,
                    NodeState::Idle
                        | NodeState::Queued
                        | NodeState::Running
                        | NodeState::WaitingHuman
                ) {
                    r.state = NodeState::Cancelled;
                    r.finished_at = Some(*now);
                    stopped += 1;
                }
            }
            cmds.push(Command::EmitEvent {
                kind: "project.cancelled".into(),
                node_id: None,
                text: Some(format!("{stopped} node(s) stopped")),
            });
            cmds.push(Command::Notify {
                level: "info".into(),
                message: "project cancelled".into(),
            });
        }
        GraphInput::Resume { now } => {
            // a cancelled run is terminal: resuming it would silently re-dispatch stopped work
            if st.cancelled {
                return (st, cmds);
            }
            st.paused = false;
            // A resume after budget exhaustion grants one more window: the cap never shrinks, so
            // without this a paused project could never dispatch again (it would re-trip the
            // gate on the very next enqueue and stay paused forever).
            if st.dispatches >= st.max_dispatches {
                let window = if st.budget_window == 0 {
                    st.max_dispatches.max(1)
                } else {
                    st.budget_window
                };
                let from = st.max_dispatches;
                st.max_dispatches = st.dispatches.saturating_add(window);
                cmds.push(Command::EmitEvent {
                    kind: "project.budget_extended".into(),
                    node_id: None,
                    text: Some(format!("max_dispatches {from} -> {}", st.max_dispatches)),
                });
            }
            st.updated_at = *now;
            cmds.push(Command::EmitEvent {
                kind: "project.resumed".into(),
                node_id: None,
                text: None,
            });
            enqueue_ready(graph, &mut st, &mut cmds, *now);
        }
        GraphInput::Tick { .. } => {}
        GraphInput::Fanout { extra, now, .. } => {
            if *extra > 0 {
                st.dispatches = st.dispatches.saturating_add(*extra);
                st.updated_at = *now;
            }
        }
        GraphInput::NodeCompleted { node_id, output, now } => {
            let mut accepted = false;
            if let Some(r) = st.runs.get_mut(node_id) {
                if r.state == NodeState::Running {
                    r.state = NodeState::Done;
                    r.output = Some(output.clone());
                    r.finished_at = Some(*now);
                    accepted = true;
                }
            }
            if accepted {
                st.updated_at = *now;
                cmds.push(Command::EmitEvent {
                    kind: "node.completed".into(),
                    node_id: Some(node_id.clone()),
                    text: None,
                });
                enqueue_ready(graph, &mut st, &mut cmds, *now);
                check_terminal(graph, &mut st, &mut cmds, *now);
            }
        }
        GraphInput::NodeCached { node_id, output, now } => {
            let mut accepted = false;
            if let Some(r) = st.runs.get_mut(node_id) {
                if r.state == NodeState::Running {
                    r.state = NodeState::Done;
                    r.output = Some(output.clone());
                    r.finished_at = Some(*now);
                    accepted = true;
                }
            }
            if accepted {
                st.updated_at = *now;
                cmds.push(Command::EmitEvent {
                    kind: "node.cached".into(),
                    node_id: Some(node_id.clone()),
                    text: None,
                });
                enqueue_ready(graph, &mut st, &mut cmds, *now);
                check_terminal(graph, &mut st, &mut cmds, *now);
            }
        }
        GraphInput::NodeFailed { node_id, error, retryable, now } => {
            let mut retry: Option<Command> = None;
            if let Some(r) = st.runs.get_mut(node_id) {
                if r.state == NodeState::Running {
                    if *retryable && r.attempt < r.max_attempts {
                        r.attempt += 1;
                        r.started_at = Some(*now);
                        let attempt = r.attempt;
                        let key = r.cache_key.unwrap_or(0);
                        let inputs = r.inputs.clone();
                        let kind = graph
                            .nodes
                            .iter()
                            .find(|n| n.id == *node_id)
                            .map(|n| n.kind);
                        cmds.push(Command::EmitEvent {
                            kind: "node.retrying".into(),
                            node_id: Some(node_id.clone()),
                            text: Some(error.clone()),
                        });
                        if let Some(k) = kind {
                            retry = Some(Command::RunNode {
                                node_id: node_id.clone(),
                                kind: k,
                                inputs,
                                cache_key: key,
                                attempt,
                            });
                        }
                    } else {
                        r.state = NodeState::Failed;
                        r.error = Some(error.clone());
                        r.finished_at = Some(*now);
                        cmds.push(Command::EmitEvent {
                            kind: "node.failed".into(),
                            node_id: Some(node_id.clone()),
                            text: Some(error.clone()),
                        });
                    }
                    st.updated_at = *now;
                }
            }
            if let Some(c) = retry {
                st.dispatches += 1;
                cmds.push(c);
            }
            enqueue_ready(graph, &mut st, &mut cmds, *now);
            check_terminal(graph, &mut st, &mut cmds, *now);
        }
        GraphInput::HumanDecision {
            node_id,
            approve,
            note,
            now,
        } => {
            let mut decided = false;
            if let Some(r) = st.runs.get_mut(node_id) {
                if r.state == NodeState::WaitingHuman {
                    if *approve {
                        let v = r.inputs.get("in").cloned().unwrap_or(Value::Null);
                        r.state = NodeState::Done;
                        r.output = Some(json!({ "out": v }));
                        r.finished_at = Some(*now);
                        cmds.push(Command::EmitEvent {
                            kind: "node.human_approved".into(),
                            node_id: Some(node_id.clone()),
                            text: None,
                        });
                    } else {
                        r.state = NodeState::Failed;
                        r.error = Some(
                            note.clone()
                                .unwrap_or_else(|| "rejected by human".to_string()),
                        );
                        r.finished_at = Some(*now);
                        cmds.push(Command::EmitEvent {
                            kind: "node.human_rejected".into(),
                            node_id: Some(node_id.clone()),
                            text: note.clone(),
                        });
                    }
                    decided = true;
                    st.updated_at = *now;
                }
            }
            if decided {
                enqueue_ready(graph, &mut st, &mut cmds, *now);
                check_terminal(graph, &mut st, &mut cmds, *now);
            }
        }
    }

    (st, cmds)
}
