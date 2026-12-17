//! P5: canvas-driven graph edits — `update_project { graph }` semantics.
//!
//! The UI mutates the graph in JS and writes it back with `update_project`. These tests pin
//! down the backend half of that contract: a changed graph invalidates the old run state
//! (state.json is dropped, status back to idle, a `project.graph_updated` event is logged),
//! an identical graph or an invalid graph leaves the run state untouched, and the edited
//! graph can be executed right away.

use musedesk_core::domain::{BotRole, Edge, Graph, Node, NodeKind, PortRef, ProjectStatus};
use musedesk_core::graph::{validate, NodeState};
use musedesk_core::store::Store;
use musedesk_runtime::bots::*;
use musedesk_runtime::executor::*;
use musedesk_runtime::projects::*;
use serde_json::json;
use std::cell::RefCell;
use std::path::PathBuf;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("musedesk-p5-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct FakeRunner {
    calls: RefCell<Vec<String>>,
    reply: String,
}

impl FakeRunner {
    fn ok(reply: &str) -> Self {
        Self {
            calls: RefCell::new(Vec::new()),
            reply: reply.to_string(),
        }
    }
}

impl NodeRunner for FakeRunner {
    fn run(&self, req: &NodeRequest) -> Result<NodeOutput, String> {
        self.calls.borrow_mut().push(req.node_id.clone());
        Ok(NodeOutput::reply(self.reply.clone()))
    }
}

fn bot_draft(name: &str, role: BotRole) -> BotDraft {
    BotDraft {
        account_id: "acc-1".into(),
        name: name.into(),
        role: Some(role),
        role_card: format!("你是{name}"),
        output_format: "Markdown".into(),
        private_memory: String::new(),
    }
}

fn project_draft(bot_id: &str) -> ProjectDraft {
    ProjectDraft {
        name: "P5 画布".into(),
        brief: "写 README".into(),
        goal: String::new(),
        member_bot_ids: vec![bot_id.to_string()],
        graph: None,
        max_dispatches: None,
        require_human_approval: false,
    }
}

const REPLY: &str = "完成。\n\n## ARTIFACT\n- status: DONE\n- files: README.md\n";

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
        from: PortRef { node: from.0.into(), port: from.1.into() },
        to: PortRef { node: to.0.into(), port: to.1.into() },
    }
}

/// Two independent BotChat branches: in → bot → out, in → bot2 → out2.
fn two_bot_graph(bot1: &str, bot2: &str) -> Graph {
    Graph {
        nodes: vec![
            node("in", NodeKind::InputText, json!({ "text": "" })),
            node("bot", NodeKind::BotChat, json!({ "botId": bot1 })),
            node("out", NodeKind::OutputFile, json!({})),
            node("bot2", NodeKind::BotChat, json!({ "botId": bot2 })),
            node("out2", NodeKind::OutputFile, json!({})),
        ],
        edges: vec![
            edge(("in", "out"), ("bot", "task")),
            edge(("bot", "out"), ("out", "content")),
            edge(("in", "out"), ("bot2", "task")),
            edge(("bot2", "out"), ("out2", "content")),
        ],
    }
}

fn state_path(store: &Store, project_id: &str) -> PathBuf {
    store.project_dir(project_id).join("state.json")
}

fn artifact_names(store: &Store, project_id: &str) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(store.project_dir(project_id).join("artifacts"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    out.sort();
    out
}

fn run_to_completion(store: &Store, project_id: &str, now: i64) -> Vec<String> {
    let project = load_project(store, project_id).unwrap();
    let mut exec = Executor::new(store.clone(), project, list_bots(store).unwrap());
    let runner = FakeRunner::ok(REPLY);
    exec.start(now, &runner).unwrap();
    assert!(exec.state.completed, "expected the graph to complete");
    let calls = runner.calls.borrow().clone();
    calls
}

// ---------------------------------------------------------------------------

#[test]
fn graph_edit_resets_state_then_runs_the_new_graph() {
    let dir = temp_dir("edit-rerun");
    let store = Store::new(&dir);
    let b1 = create_bot(&store, bot_draft("主程", BotRole::Lead), 1_000).unwrap();
    let b2 = create_bot(&store, bot_draft("评审", BotRole::Reviewer), 1_001).unwrap();
    let project = create_project(&store, project_draft(&b1.id), 2_000).unwrap();

    let first = run_to_completion(&store, &project.id, 3_000);
    assert_eq!(first, vec!["bot".to_string()]);
    assert!(state_path(&store, &project.id).exists());
    assert_eq!(load_project(&store, &project.id).unwrap().status, ProjectStatus::Completed);

    // edit the graph from the canvas: add a second bot branch
    let new_graph = two_bot_graph(&b1.id, &b2.id);
    validate(&new_graph).unwrap();
    let patched = update_project(
        &store,
        &project.id,
        ProjectPatch { graph: Some(new_graph.clone()), ..Default::default() },
        4_000,
    )
    .unwrap();
    assert_eq!(patched.graph, new_graph);
    assert_eq!(patched.status, ProjectStatus::Idle, "graph edit sends the project back to idle");
    assert_eq!(patched.dispatches, 0);
    assert!(patched.completed_at.is_none());
    assert_eq!(patched.updated_at, 4_000);
    assert!(!state_path(&store, &project.id).exists(), "stale state.json must be dropped");

    let evs = store.read_events(&project.id).unwrap();
    let last = evs.last().unwrap();
    assert_eq!(last.kind, "project.graph_updated");
    assert_eq!(last.text.as_deref(), Some("5 nodes / 4 edges"));
    assert_eq!(last.ts, 4_000);

    // persisted graph == edited graph
    assert_eq!(load_project(&store, &project.id).unwrap().graph, new_graph);

    // a fresh executor starts from a clean state for the new node set
    let reloaded = load_project(&store, &project.id).unwrap();
    let mut exec = Executor::new(store.clone(), reloaded, list_bots(&store).unwrap());
    assert_eq!(exec.state.runs.len(), 5);
    assert!(exec.state.runs.contains_key("bot2"));
    assert_eq!(exec.state.runs["bot2"].state, NodeState::Idle);
    assert!(!exec.state.started);

    // the edited graph runs: the untouched `bot` branch hits the cache from the first run,
    // only the newly added branch is dispatched to a webview
    let runner = FakeRunner::ok(REPLY);
    exec.start(5_000, &runner).unwrap();
    let called = runner.calls.borrow().clone();
    assert_eq!(called, vec!["bot2".to_string()]);
    assert!(exec.state.completed);
    assert_eq!(exec.state.runs["bot"].state, NodeState::Done);
    assert_eq!(exec.state.runs["bot2"].state, NodeState::Done);
    let arts = artifact_names(&store, &project.id);
    assert!(arts.contains(&"bot2-1.md".to_string()), "{arts:?}");
    // out2 has the same config + same input content as `out`, so it is a content-addressed
    // cache hit (its artifact is not rewritten) — but the node itself is Done
    assert_eq!(exec.state.runs["out2"].state, NodeState::Done);
    let out2_cache_key = exec.state.runs["out2"].cache_key.unwrap();
    assert_eq!(Some(out2_cache_key), exec.state.runs["out"].cache_key);
}

#[test]
fn identical_graph_keeps_run_state() {
    let dir = temp_dir("same-graph");
    let store = Store::new(&dir);
    let b1 = create_bot(&store, bot_draft("主程", BotRole::Lead), 1_000).unwrap();
    let project = create_project(&store, project_draft(&b1.id), 2_000).unwrap();
    run_to_completion(&store, &project.id, 3_000);
    let before = load_project(&store, &project.id).unwrap();
    assert_eq!(before.status, ProjectStatus::Completed);
    let events_before = store.read_events(&project.id).unwrap().len();

    // the UI always sends the whole graph back; an unchanged graph must not wipe the run
    let patched = update_project(
        &store,
        &project.id,
        ProjectPatch {
            graph: Some(before.graph.clone()),
            brief: Some("只改了 brief".into()),
            ..Default::default()
        },
        4_000,
    )
    .unwrap();
    assert_eq!(patched.status, ProjectStatus::Completed);
    assert_eq!(patched.dispatches, before.dispatches);
    assert!(patched.completed_at.is_some());
    assert_eq!(patched.brief, "只改了 brief");
    assert!(state_path(&store, &project.id).exists());
    let evs = store.read_events(&project.id).unwrap();
    assert_eq!(evs.len(), events_before, "no graph_updated event for an identical graph");
}

#[test]
fn invalid_graph_edit_is_rejected_and_leaves_state_alone() {
    let dir = temp_dir("bad-edit");
    let store = Store::new(&dir);
    let b1 = create_bot(&store, bot_draft("主程", BotRole::Lead), 1_000).unwrap();
    let project = create_project(&store, project_draft(&b1.id), 2_000).unwrap();
    run_to_completion(&store, &project.id, 3_000);
    let before = load_project(&store, &project.id).unwrap();
    let events_before = store.read_events(&project.id).unwrap().len();

    // type mismatch: bot_chat.out (text) -> merge_concat.candidates (json)
    let bad = Graph {
        nodes: vec![
            node("in", NodeKind::InputText, json!({ "text": "" })),
            node("bot", NodeKind::BotChat, json!({ "botId": b1.id })),
            node("cat", NodeKind::MergeConcat, json!({})),
        ],
        edges: vec![
            edge(("in", "out"), ("bot", "task")),
            edge(("bot", "out"), ("cat", "candidates")),
        ],
    };
    let err = update_project(
        &store,
        &project.id,
        ProjectPatch { graph: Some(bad), ..Default::default() },
        4_000,
    )
    .unwrap_err();
    assert!(err.contains("invalid graph"), "{err}");
    assert!(err.contains("port type mismatch"), "{err}");

    // cycle: out is a sink so wire bot.out -> cat.candidates? use two bots feeding each other
    let cyclic = Graph {
        nodes: vec![
            node("a", NodeKind::BotChat, json!({ "botId": b1.id })),
            node("b", NodeKind::BotChat, json!({ "botId": b1.id })),
        ],
        edges: vec![
            edge(("a", "out"), ("b", "task")),
            edge(("b", "out"), ("a", "task")),
        ],
    };
    let err = update_project(
        &store,
        &project.id,
        ProjectPatch { graph: Some(cyclic), ..Default::default() },
        4_000,
    )
    .unwrap_err();
    assert!(err.contains("cycle"), "{err}");

    // nothing moved
    let after = load_project(&store, &project.id).unwrap();
    assert_eq!(after.graph, before.graph);
    assert_eq!(after.status, ProjectStatus::Completed);
    assert_eq!(after.updated_at, before.updated_at);
    assert!(state_path(&store, &project.id).exists());
    assert_eq!(store.read_events(&project.id).unwrap().len(), events_before);
}

#[test]
fn multi_bot_pool_graph_validates_and_persists() {
    let dir = temp_dir("pool-graph");
    let store = Store::new(&dir);
    let b1 = create_bot(&store, bot_draft("主程", BotRole::Lead), 1_000).unwrap();
    let b2 = create_bot(&store, bot_draft("评审", BotRole::Reviewer), 1_001).unwrap();
    let project = create_project(&store, project_draft(&b1.id), 2_000).unwrap();

    // in → bot_pool → merge_concat → out (the reducer already supports these kinds; P5 makes
    // them reachable from the canvas)
    let pool_graph = Graph {
        nodes: vec![
            node("in", NodeKind::InputText, json!({ "text": "" })),
            node("pool", NodeKind::BotPool, json!({ "botIds": [b1.id, b2.id] })),
            node("cat", NodeKind::MergeConcat, json!({})),
            node("out", NodeKind::OutputFile, json!({})),
        ],
        edges: vec![
            edge(("in", "out"), ("pool", "task")),
            edge(("pool", "out"), ("cat", "candidates")),
            edge(("cat", "out"), ("out", "content")),
        ],
    };
    validate(&pool_graph).unwrap();
    let patched = update_project(
        &store,
        &project.id,
        ProjectPatch { graph: Some(pool_graph.clone()), ..Default::default() },
        3_000,
    )
    .unwrap();
    assert_eq!(patched.graph, pool_graph);
    let raw = std::fs::read_to_string(store.project_dir(&project.id).join("project.json")).unwrap();
    assert!(raw.contains("\"type\": \"bot_pool\""), "node kind is serialized as snake_case");
    assert!(raw.contains("\"botIds\""));
    // a wildcard sink still accepts a text producer: cat.out (text) -> out.content (any)
    assert!(validate(&load_project(&store, &project.id).unwrap().graph).is_ok());
}
