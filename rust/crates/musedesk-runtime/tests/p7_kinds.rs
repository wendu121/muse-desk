//! P7: the remaining palette kinds get real executor paths + `merge_judge` gets a judge bot.
//!
//! Before P7 `input_file` / `loop_map` / `trigger_schedule` / `subgraph` were reducer-only (the
//! palette marked them "执行器未支持" and a run died in `WebviewRunner`), `merge_judge` could only
//! score keywords, `branch_if.field` read a single top-level key, and `transform`'s `{{in}}`
//! substitution was raw (a quote or newline in the input produced invalid JSON). These tests pin
//! the new contract:
//! - `input_file` reads a path relative to the project dir (escapes / absolute paths are config
//!   errors, a read failure stays retryable), `loop_map` renders `{{item}}` / `{{index}}` /
//!   `{{item_json}}` per item (capped by `maxItems`), `trigger_schedule` emits the trigger
//!   timestamp, `subgraph` runs the referenced project in a fresh nested executor and charges
//!   its dispatches to the parent budget (self / missing / unknown / too-deep = config errors);
//! - `merge_judge` with `config.judgeBotId` dispatches that bot with the criteria + numbered
//!   candidates and takes the 1-based candidate number from its reply;
//! - `transform` gains `{{in_str}}` (escaped for a JSON string) and `{{in_json}}` (one JSON
//!   value); `branch_if.field` follows a dotted path (`data.verdict`).

use musedesk_core::domain::{BotRole, Edge, Graph, Node, NodeKind, PortRef, Project, ProjectStatus};
use musedesk_core::graph::NodeState;
use musedesk_core::store::Store;
use musedesk_runtime::bots::*;
use musedesk_runtime::executor::*;
use musedesk_runtime::projects::*;
use serde_json::json;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("musedesk-p7-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Replies per bot id (`"ok"` when the bot has no scripted reply); records `(node, bot, prompt)`.
struct ScriptRunner {
    calls: RefCell<Vec<(String, String, String)>>,
    replies: BTreeMap<String, String>,
}

impl ScriptRunner {
    fn new(replies: Vec<(&str, &str)>) -> Self {
        Self {
            calls: RefCell::new(Vec::new()),
            replies: replies
                .into_iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        }
    }

    fn bot_ids(&self) -> Vec<String> {
        self.calls.borrow().iter().map(|(_, b, _)| b.clone()).collect()
    }

    fn prompt_of(&self, bot_id: &str) -> String {
        self.calls
            .borrow()
            .iter()
            .find(|(_, b, _)| b == bot_id)
            .map(|(_, _, p)| p.clone())
            .unwrap_or_default()
    }
}

impl NodeRunner for ScriptRunner {
    fn run(&self, req: &NodeRequest) -> Result<NodeOutput, String> {
        let bot = req.bot_id.clone().unwrap_or_default();
        self.calls
            .borrow_mut()
            .push((req.node_id.clone(), bot.clone(), req.prompt.clone().unwrap_or_default()));
        match self.replies.get(&bot) {
            Some(text) => Ok(NodeOutput::reply(text.clone())),
            None => Ok(NodeOutput::reply("ok")),
        }
    }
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
        name: "P7 剩余节点".into(),
        brief: "写 README".into(),
        goal: String::new(),
        member_bot_ids: vec![member.to_string()],
        graph: None,
        max_dispatches: None,
        require_human_approval: false,
    }
}

/// A project whose default single-bot graph is replaced right away by `set_graph`: the
/// throwaway member bot exists only because `create_project` needs one when no graph is given.
fn scratch_project(store: &Store, now: i64) -> Project {
    let b = create_bot(store, bot_draft("占位成员"), now - 1).unwrap();
    create_project(store, project_draft(&b.id), now).unwrap()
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
        from: PortRef { node: from.0.into(), port: from.1.into() },
        to: PortRef { node: to.0.into(), port: to.1.into() },
    }
}

fn set_graph(store: &Store, project_id: &str, graph: Graph) {
    update_project(
        store,
        project_id,
        ProjectPatch { graph: Some(graph), ..Default::default() },
        1_500,
    )
    .unwrap();
}

fn reply(body: &str) -> String {
    format!("{body}\n\n## ARTIFACT\n- status: DONE\n")
}

fn exec_for(store: &Store, project_id: &str) -> Executor {
    Executor::new(
        store.clone(),
        load_project(store, project_id).unwrap(),
        list_bots(store).unwrap(),
    )
}

fn retrying_events(store: &Store, project_id: &str) -> usize {
    store
        .read_events(project_id)
        .unwrap()
        .iter()
        .filter(|e| e.kind == "node.retrying")
        .count()
}

// ---------------------------------------------------------------------------
// input_file
// ---------------------------------------------------------------------------

#[test]
fn input_file_reads_a_project_relative_file_and_rejects_escapes() {
    let dir = temp_dir("input-file");
    let store = Store::new(&dir);
    let project = scratch_project(&store, 2_000);
    let pdir = store.project_dir(&project.id);
    std::fs::create_dir_all(pdir.join("notes")).unwrap();
    std::fs::write(pdir.join("notes").join("brief.txt"), "素材：量子计算\n").unwrap();
    let runner = ScriptRunner::new(vec![]);

    // (a) happy path: relative path inside the project dir, content on `out`
    set_graph(
        &store,
        &project.id,
        Graph {
            nodes: vec![node("src", NodeKind::InputFile, json!({ "path": "notes/brief.txt" }))],
            edges: vec![],
        },
    );
    let mut exec = exec_for(&store, &project.id);
    exec.start(3_000, &runner).unwrap();
    let out = exec.state.runs["src"].output.clone().unwrap();
    assert_eq!(out["out"], "素材：量子计算\n", "{out}");
    assert_eq!(out["path"], "notes/brief.txt");
    assert_eq!(out["bytes"].as_u64(), Some("素材：量子计算\n".len() as u64));
    assert!(exec.state.completed);
    assert_eq!(exec.state.dispatches, 1);

    // (b) missing path / `..` escape / absolute path: deterministic config errors, no retry.
    // The absolute path must be absolute on the host OS: on unix `/etc/passwd` is absolute, on
    // Windows a rooted path without a drive prefix is NOT absolute (`is_absolute()` needs both),
    // so use a drive-qualified path there — otherwise this case silently exercises the
    // "components" branch and the test fails on Linux.
    let abs: &str = if cfg!(windows) { "C:/Windows/win.ini" } else { "/etc/passwd" };
    let cases: [(&str, serde_json::Value, &str); 3] = [
        ("empty", json!({}), "config.path is required"),
        ("dotdot", json!({ "path": "../outside.txt" }), "must stay inside the project directory"),
        ("abs", json!({ "path": abs }), "must be relative to the project directory"),
    ];
    for (tag, config, needle) in cases {
        set_graph(
            &store,
            &project.id,
            Graph {
                nodes: vec![node("src", NodeKind::InputFile, config)],
                edges: vec![],
            },
        );
        let mut exec = exec_for(&store, &project.id);
        exec.start(4_000, &runner).unwrap();
        assert_eq!(exec.state.runs["src"].state, NodeState::Failed, "{tag}");
        assert_eq!(exec.state.runs["src"].attempt, 1, "{tag}: no retry attempt was started");
        let err = exec.state.runs["src"].error.clone().unwrap();
        assert!(err.contains(needle), "{tag}: {err}");
        assert_eq!(exec.state.dispatches, 1, "{tag}: the retry was not charged");
        assert_eq!(retrying_events(&store, &project.id), 0, "{tag}: no node.retrying");
        assert!(exec.state.failed, "{tag}");
    }

    // (c) an unreadable file is an I/O failure -> retryable (attempt 2, node.retrying)
    set_graph(
        &store,
        &project.id,
        Graph {
            nodes: vec![node("src", NodeKind::InputFile, json!({ "path": "notes/missing.txt" }))],
            edges: vec![],
        },
    );
    let mut exec = exec_for(&store, &project.id);
    exec.start(5_000, &runner).unwrap();
    assert_eq!(exec.state.runs["src"].state, NodeState::Failed);
    assert_eq!(exec.state.runs["src"].attempt, 2, "a read failure is retried");
    assert!(exec.state.runs["src"]
        .error
        .as_deref()
        .unwrap()
        .contains("cannot read notes/missing.txt"));
    assert_eq!(exec.state.dispatches, 2, "one dispatch per attempt");
    assert_eq!(retrying_events(&store, &project.id), 1);
}

// ---------------------------------------------------------------------------
// loop_map
// ---------------------------------------------------------------------------

#[test]
fn loop_map_renders_each_item_and_truncates_at_max_items() {
    let dir = temp_dir("loop-map");
    let store = Store::new(&dir);
    let project = scratch_project(&store, 2_000);
    let runner = ScriptRunner::new(vec![]);

    // (a) config template + maxItems: 3 items, cap 2 -> truncated
    // in(text JSON array) -> x(empty template: parse as JSON) -> loop.list
    set_graph(
        &store,
        &project.id,
        Graph {
            nodes: vec![
                node("in", NodeKind::InputText, json!({ "text": "[\"a\",\"b\",\"c\"]" })),
                node("x", NodeKind::Transform, json!({})),
                node(
                    "loop",
                    NodeKind::LoopMap,
                    json!({ "maxItems": 2, "template": "第{{index}}项={{item}}" }),
                ),
            ],
            edges: vec![
                edge(("in", "out"), ("x", "in")),
                edge(("x", "out"), ("loop", "list")),
            ],
        },
    );
    let mut exec = exec_for(&store, &project.id);
    exec.start(3_000, &runner).unwrap();
    let out = exec.state.runs["loop"].output.clone().unwrap();
    assert_eq!(out["out"], json!(["第0项=a", "第1项=b"]), "{out}");
    assert_eq!(out["count"], 2);
    assert_eq!(out["truncated"], true);
    assert!(exec.state.completed);

    // (b) the `template` port wins over config.template; no truncation when under maxItems
    set_graph(
        &store,
        &project.id,
        Graph {
            nodes: vec![
                node("in", NodeKind::InputText, json!({ "text": "[\"x\",\"y\"]" })),
                node("x", NodeKind::Transform, json!({})),
                node("tpl", NodeKind::InputText, json!({ "text": "<{{item}}>" })),
                node("loop", NodeKind::LoopMap, json!({ "maxItems": 10, "template": "IGNORED" })),
            ],
            edges: vec![
                edge(("in", "out"), ("x", "in")),
                edge(("x", "out"), ("loop", "list")),
                edge(("tpl", "out"), ("loop", "template")),
            ],
        },
    );
    let mut exec = exec_for(&store, &project.id);
    exec.start(4_000, &runner).unwrap();
    let out = exec.state.runs["loop"].output.clone().unwrap();
    assert_eq!(out["out"], json!(["<x>", "<y>"]), "{out}");
    assert_eq!(out["count"], 2);
    assert_eq!(out["truncated"], false);
    assert!(exec.state.completed);

    // (c) a non-array list is a deterministic config error: one attempt, no retry
    set_graph(
        &store,
        &project.id,
        Graph {
            nodes: vec![
                node("in", NodeKind::InputText, json!({ "text": "42" })),
                node("x", NodeKind::Transform, json!({})),
                node("loop", NodeKind::LoopMap, json!({ "maxItems": 10 })),
            ],
            edges: vec![
                edge(("in", "out"), ("x", "in")),
                edge(("x", "out"), ("loop", "list")),
            ],
        },
    );
    let mut exec = exec_for(&store, &project.id);
    exec.start(5_000, &runner).unwrap();
    assert_eq!(exec.state.runs["loop"].state, NodeState::Failed);
    assert_eq!(exec.state.runs["loop"].attempt, 1, "no retry attempt was started");
    let err = exec.state.runs["loop"].error.clone().unwrap();
    assert!(err.contains("list input must be a JSON array"), "{err}");
    assert_eq!(retrying_events(&store, &project.id), 0);
    assert!(exec.state.failed);
}

// ---------------------------------------------------------------------------
// trigger_schedule
// ---------------------------------------------------------------------------

#[test]
fn trigger_schedule_emits_the_trigger_timestamp() {
    let dir = temp_dir("trigger");
    let store = Store::new(&dir);
    let project = scratch_project(&store, 2_000);
    set_graph(
        &store,
        &project.id,
        Graph {
            nodes: vec![node("tick", NodeKind::TriggerSchedule, json!({ "cron": "*/5 * * * *" }))],
            edges: vec![],
        },
    );
    let runner = ScriptRunner::new(vec![]);
    let mut exec = exec_for(&store, &project.id);
    exec.start(12_345, &runner).unwrap();
    let out = exec.state.runs["tick"].output.clone().unwrap();
    assert_eq!(out["out"], "12345", "out is the trigger timestamp as text: {out}");
    assert_eq!(out["firedAt"], 12_345);
    assert_eq!(out["cron"], "*/5 * * * *");
    assert!(exec.state.completed);
    assert_eq!(exec.state.dispatches, 1);
}

// ---------------------------------------------------------------------------
// subgraph
// ---------------------------------------------------------------------------

#[test]
fn subgraph_runs_the_referenced_project_and_charges_its_dispatches() {
    let dir = temp_dir("subgraph");
    let store = Store::new(&dir);
    let child = scratch_project(&store, 2_000);
    set_graph(
        &store,
        &child.id,
        Graph {
            nodes: vec![
                node("in", NodeKind::InputText, json!({ "text": "world" })),
                node("x", NodeKind::Transform, json!({ "template": "{\"msg\":\"hello {{in}}\"}" })),
            ],
            edges: vec![edge(("in", "out"), ("x", "in"))],
        },
    );
    let parent = scratch_project(&store, 2_001);
    set_graph(
        &store,
        &parent.id,
        Graph {
            nodes: vec![
                node("in", NodeKind::InputText, json!({ "text": "go" })),
                node("sg", NodeKind::Subgraph, json!({ "projectId": child.id })),
                node("out", NodeKind::OutputFile, json!({})),
            ],
            edges: vec![
                edge(("in", "out"), ("sg", "in")),
                edge(("sg", "out"), ("out", "content")),
            ],
        },
    );

    let runner = ScriptRunner::new(vec![]);
    let mut exec = exec_for(&store, &parent.id);
    exec.start(3_000, &runner).unwrap();
    assert!(exec.state.completed, "{:?}", exec.state.runs["sg"]);
    let sg = exec.state.runs["sg"].output.clone().unwrap();
    assert_eq!(sg["out"], json!({ "msg": "hello world" }), "{sg}");
    assert_eq!(sg["projectId"], child.id);
    assert_eq!(sg["dispatches"], 2, "child ran in + transform");
    // parent budget: in(1) + subgraph(1) + the child's 2 dispatches (charged via Fanout) + out(1)
    assert_eq!(exec.state.dispatches, 5);
    // the child ran in memory only: it is NOT persisted as a side effect of the subgraph node
    assert_eq!(load_project(&store, &child.id).unwrap().status, ProjectStatus::Idle);
    assert!(!store.project_dir(&child.id).join("state.json").exists());
    let child_events =
        std::fs::read_to_string(store.project_dir(&child.id).join("events.jsonl")).unwrap_or_default();
    assert!(
        !child_events.contains("project.started") && !child_events.contains("node.dispatched"),
        "the nested run appended to the child's event log: {child_events}"
    );
    // and the sink artifact carries the child's output
    let text = std::fs::read_to_string(store.project_dir(&parent.id).join("artifacts").join("out-1.md")).unwrap();
    assert!(text.contains("hello world"), "{text}");
}

/// A child project with **two** sinks (`x` and `y`, both fed by `in`) must run both branches to
/// `done` and forward `{ sinkId: out }` on the subgraph node's `out` port.
#[test]
fn subgraph_with_several_sinks_forwards_an_object_keyed_by_sink_id() {
    let dir = temp_dir("subgraph-multisink");
    let store = Store::new(&dir);
    let child = scratch_project(&store, 2_000);
    set_graph(
        &store,
        &child.id,
        Graph {
            nodes: vec![
                node("in", NodeKind::InputText, json!({ "text": "multi" })),
                node("x", NodeKind::Transform, json!({ "template": "{\"k\":\"x\",\"v\":\"{{in}}\"}" })),
                node("y", NodeKind::Transform, json!({ "template": "{\"k\":\"y\",\"v\":\"{{in}}\"}" })),
            ],
            edges: vec![
                edge(("in", "out"), ("x", "in")),
                edge(("in", "out"), ("y", "in")),
            ],
        },
    );
    let parent = scratch_project(&store, 2_001);
    set_graph(
        &store,
        &parent.id,
        Graph {
            nodes: vec![
                node("sg", NodeKind::Subgraph, json!({ "projectId": child.id })),
                node("out", NodeKind::OutputFile, json!({})),
            ],
            edges: vec![edge(("sg", "out"), ("out", "content"))],
        },
    );

    let runner = ScriptRunner::new(vec![]);
    let mut exec = exec_for(&store, &parent.id);
    exec.start(3_000, &runner).unwrap();
    assert!(
        exec.state.completed,
        "sg={:?} dispatches={}",
        exec.state.runs["sg"],
        exec.state.dispatches
    );
    let sg = exec.state.runs["sg"].output.clone().unwrap();
    assert_eq!(sg["out"], json!({ "x": {"k":"x","v":"multi"}, "y": {"k":"y","v":"multi"} }), "{sg}");
    assert_eq!(sg["dispatches"], 3, "child ran in + x + y: {sg}");
    // parent graph here is just sg -> out: sg(1) + the child's 3 (charged via Fanout) + out(1)
    assert_eq!(
        exec.state.dispatches,
        1 + 3 + 1,
        "sg + child + out; got {} runs={:?}",
        exec.state.dispatches,
        exec.state.runs.values().map(|r| (r.node_id.clone(), r.state.clone(), r.attempt)).collect::<Vec<_>>()
    );
    let text = std::fs::read_to_string(store.project_dir(&parent.id).join("artifacts").join("out-1.md")).unwrap();
    assert!(text.contains("\"k\":\"x\"") && text.contains("\"k\":\"y\""), "{text}");
}

fn dir_names(p: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(p)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().to_string())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// A `subgraph` node must not clobber the child project's own run: the nested executor is
/// in-memory (`persist = false`), so `project.json` / `state.json` / `cache.json` /
/// `events.jsonl` / `artifacts/` keep the bytes the child's standalone run wrote, and the
/// subgraph invocation is logged on the *parent* event log instead.
#[test]
fn subgraph_does_not_overwrite_the_child_projects_saved_state() {
    let dir = temp_dir("subgraph-state");
    let store = Store::new(&dir);
    let child = scratch_project(&store, 2_000);
    set_graph(
        &store,
        &child.id,
        Graph {
            nodes: vec![
                node("in", NodeKind::InputText, json!({ "text": "world" })),
                node("x", NodeKind::Transform, json!({ "template": "{\"msg\":\"hello {{in}}\"}" })),
                node("out", NodeKind::OutputFile, json!({})),
            ],
            edges: vec![
                edge(("in", "out"), ("x", "in")),
                edge(("x", "out"), ("out", "content")),
            ],
        },
    );

    // 1. the child runs standalone: it writes its own state.json / cache.json / events.jsonl
    let runner = ScriptRunner::new(vec![]);
    let mut child_exec = exec_for(&store, &child.id);
    child_exec.start(2_500, &runner).unwrap();
    assert!(child_exec.state.completed);
    let cdir = store.project_dir(&child.id);
    let snapshot = |name: &str| std::fs::read(cdir.join(name)).unwrap_or_default();
    let artifacts_of = || -> Vec<(String, Vec<u8>)> {
        dir_names(&cdir.join("artifacts"))
            .into_iter()
            .map(|n| {
                let bytes = std::fs::read(cdir.join("artifacts").join(&n)).unwrap();
                (n, bytes)
            })
            .collect()
    };
    let state_before = snapshot("state.json");
    let cache_before = snapshot("cache.json");
    let events_before = snapshot("events.jsonl");
    let project_before = snapshot("project.json");
    let artifacts_before = artifacts_of();
    assert!(!state_before.is_empty() && !events_before.is_empty());
    assert_eq!(artifacts_before.len(), 1, "the child's out node wrote one artifact");

    // 2. a parent project runs the child as a subgraph node
    let parent = scratch_project(&store, 2_100);
    set_graph(
        &store,
        &parent.id,
        Graph {
            nodes: vec![node("sg", NodeKind::Subgraph, json!({ "projectId": child.id }))],
            edges: vec![],
        },
    );
    let mut parent_exec = exec_for(&store, &parent.id);
    parent_exec.start(3_000, &runner).unwrap();
    assert!(parent_exec.state.completed, "{:?}", parent_exec.state.runs["sg"]);
    let sg = parent_exec.state.runs["sg"].output.clone().unwrap();
    // the child's sink is its `out` (OutputFile) node, so the forwarded value is its empty output
    assert_eq!(sg["projectId"], child.id, "{sg}");
    assert_eq!(sg["dispatches"], 3, "child ran in + transform + out: {sg}");

    // 3. every child file is byte-identical, and the invocation shows up on the parent log
    assert_eq!(snapshot("state.json"), state_before, "child state.json was overwritten");
    assert_eq!(snapshot("cache.json"), cache_before, "child cache.json was overwritten");
    assert_eq!(snapshot("events.jsonl"), events_before, "child events.jsonl was appended to");
    assert_eq!(snapshot("project.json"), project_before, "child project.json was overwritten");
    assert_eq!(artifacts_of(), artifacts_before, "child artifacts changed");
    let parent_events =
        std::fs::read_to_string(store.project_dir(&parent.id).join("events.jsonl")).unwrap();
    assert!(parent_events.contains("node.subgraph"), "{parent_events}");
    assert!(parent_events.contains(&child.id), "{parent_events}");
}

#[test]
fn subgraph_rejects_missing_self_and_unknown_projects() {
    let dir = temp_dir("subgraph-bad");
    let store = Store::new(&dir);
    let project = scratch_project(&store, 2_000);
    let runner = ScriptRunner::new(vec![]);
    let cases: [(serde_json::Value, &str); 3] = [
        (json!({}), "config.projectId is required"),
        (json!({ "projectId": project.id.clone() }), "cannot reference itself"),
        (json!({ "projectId": "ghost" }), "cannot load project ghost"),
    ];
    for (i, (config, needle)) in cases.iter().enumerate() {
        set_graph(
            &store,
            &project.id,
            Graph {
                nodes: vec![node("sg", NodeKind::Subgraph, config.clone())],
                edges: vec![],
            },
        );
        let mut exec = exec_for(&store, &project.id);
        exec.start(3_000 + i as i64, &runner).unwrap();
        assert_eq!(exec.state.runs["sg"].state, NodeState::Failed, "{needle}");
        assert_eq!(exec.state.runs["sg"].attempt, 1, "{needle}: no retry attempt was started");
        let err = exec.state.runs["sg"].error.clone().unwrap();
        assert!(err.contains(needle), "{err}");
        assert_eq!(exec.state.dispatches, 1, "{needle}: the retry was not charged");
        assert_eq!(retrying_events(&store, &project.id), 0, "{needle}: no node.retrying");
        assert!(exec.state.failed, "{needle}");
    }
}

#[test]
fn subgraph_mutual_recursion_stops_at_the_depth_limit() {
    let dir = temp_dir("subgraph-cycle");
    let store = Store::new(&dir);
    let a = scratch_project(&store, 2_000);
    let b = scratch_project(&store, 2_001);
    set_graph(
        &store,
        &a.id,
        Graph {
            nodes: vec![
                node("in", NodeKind::InputText, json!({ "text": "a" })),
                node("sg", NodeKind::Subgraph, json!({ "projectId": b.id })),
            ],
            edges: vec![edge(("in", "out"), ("sg", "in"))],
        },
    );
    set_graph(
        &store,
        &b.id,
        Graph {
            nodes: vec![
                node("in", NodeKind::InputText, json!({ "text": "b" })),
                node("sg", NodeKind::Subgraph, json!({ "projectId": a.id })),
            ],
            edges: vec![edge(("in", "out"), ("sg", "in"))],
        },
    );
    let runner = ScriptRunner::new(vec![]);
    let mut exec = exec_for(&store, &a.id);
    // without the depth guard this would recurse forever; with it the node fails (config error
    // at depth 3 bubbles up as a retryable child failure) and the project ends Failed
    exec.start(3_000, &runner).unwrap();
    assert_eq!(exec.state.runs["sg"].state, NodeState::Failed);
    assert!(exec.state.runs["sg"].attempt >= 1);
    assert!(exec.state.failed, "mutual recursion must terminate");
}

// ---------------------------------------------------------------------------
// merge_judge with judgeBotId
// ---------------------------------------------------------------------------

fn judge_graph(bot_ids: &[String], judge_config: serde_json::Value, task: &str) -> Graph {
    let ids: Vec<serde_json::Value> = bot_ids.iter().map(|b| json!(b)).collect();
    let mut merge_config = judge_config;
    if let serde_json::Value::Object(ref mut m) = merge_config {
        m.insert("criteria".into(), json!("性能,安全"));
    }
    Graph {
        nodes: vec![
            node("in", NodeKind::InputText, json!({ "text": task })),
            node("pool", NodeKind::BotPool, json!({ "botIds": ids })),
            node("merge", NodeKind::MergeJudge, merge_config),
            node("out", NodeKind::OutputFile, json!({})),
        ],
        edges: vec![
            edge(("in", "out"), ("pool", "task")),
            edge(("pool", "out"), ("merge", "candidates")),
            edge(("merge", "out"), ("out", "content")),
        ],
    }
}

#[test]
fn judge_bot_picks_a_candidate_by_number() {
    let dir = temp_dir("judge-bot");
    let store = Store::new(&dir);
    let b1 = create_bot(&store, bot_draft("甲"), 1_000).unwrap();
    let b2 = create_bot(&store, bot_draft("乙"), 1_001).unwrap();
    let judge = create_bot(&store, bot_draft("裁判"), 1_002).unwrap();
    let project = scratch_project(&store, 2_000);

    // (a) judge bot replies "2" -> candidate 2 wins (keyword scoring would also pick 2 here, so
    // the reply is deliberately the only thing that decides: "1" is tested below)
    set_graph(
        &store,
        &project.id,
        judge_graph(
            &[b1.id.clone(), b2.id.clone()],
            json!({ "judgeBotId": judge.id }),
            "评审：挑一份方案",
        ),
    );
    let runner = ScriptRunner::new(vec![
        (&b1.id, &reply("方案甲：性能一般")),
        (&b2.id, &reply("方案乙：性能强，安全")),
        (&judge.id, "2"),
    ]);
    let mut exec = exec_for(&store, &project.id);
    exec.start(3_000, &runner).unwrap();
    assert!(exec.state.completed, "{:?}", exec.state.runs["merge"]);
    let judged = exec.state.runs["merge"].output.clone().unwrap();
    assert_eq!(judged["out"], "方案乙：性能强，安全", "{judged}");
    assert_eq!(judged["choice"], 2);
    assert_eq!(judged["judge"], json!(judge.id));
    assert_eq!(judged["keywords"], json!(["性能", "安全"]));
    // the judge got one BotChat dispatch on the merge node, with criteria + numbered candidates
    assert_eq!(runner.bot_ids(), vec![b1.id.clone(), b2.id.clone(), judge.id.clone()]);
    let prompt = runner.prompt_of(&judge.id);
    assert!(prompt.contains("评审标准：性能,安全"), "{prompt}");
    assert!(prompt.contains(&format!("1. [{}] 方案甲：性能一般", b1.id)), "{prompt}");
    assert!(prompt.contains(&format!("2. [{}] 方案乙：性能强，安全", b2.id)), "{prompt}");
    // in(1) + pool(1) + extra worker(1) + merge(1) + out(1)
    assert_eq!(exec.state.dispatches, 5);

    set_graph(
        &store,
        &project.id,
        judge_graph(
            &[b1.id.clone(), b2.id.clone()],
            json!({ "judgeBotId": judge.id }),
            "评审：第二份方案",
        ),
    );
    // (b) candidates differ from (a) so the content-addressed cache does not replay (a)'s
    // result; the judge replies "选 1" -> candidate 1 wins even though it has fewer keyword hits
    let runner = ScriptRunner::new(vec![
        (&b1.id, &reply("方案甲：性能一般（第二版）")),
        (&b2.id, &reply("方案乙：性能强，安全（第二版）")),
        (&judge.id, "选 1"),
    ]);
    let mut exec = exec_for(&store, &project.id);
    exec.start(4_000, &runner).unwrap();
    let judged = exec.state.runs["merge"].output.clone().unwrap();
    assert_eq!(judged["out"], "方案甲：性能一般（第二版）", "the judge's number wins: {judged}");
    assert_eq!(judged["choice"], 1);

    // (c) unknown judge bot -> deterministic config error, one attempt, no retry
    set_graph(
        &store,
        &project.id,
        judge_graph(
            &[b1.id.clone(), b2.id.clone()],
            json!({ "judgeBotId": "ghost" }),
            "评审：第三份方案",
        ),
    );
    let runner = ScriptRunner::new(vec![
        (&b1.id, &reply("方案甲：性能一般")),
        (&b2.id, &reply("方案乙：性能强，安全")),
    ]);
    let mut exec = exec_for(&store, &project.id);
    exec.start(5_000, &runner).unwrap();
    assert_eq!(exec.state.runs["merge"].state, NodeState::Failed);
    assert_eq!(exec.state.runs["merge"].attempt, 1, "no retry attempt was started");
    let err = exec.state.runs["merge"].error.clone().unwrap();
    assert!(err.contains("unknown judge bot ghost"), "{err}");
    assert_eq!(retrying_events(&store, &project.id), 0);
    assert!(exec.state.failed);

    // (d) a judge reply with no candidate number is retryable: 2 attempts, node.retrying once
    set_graph(
        &store,
        &project.id,
        judge_graph(
            &[b1.id.clone(), b2.id.clone()],
            json!({ "judgeBotId": judge.id }),
            "评审：第四份方案",
        ),
    );
    let runner = ScriptRunner::new(vec![
        (&b1.id, &reply("方案甲：性能一般（第三版）")),
        (&b2.id, &reply("方案乙：性能强，安全（第三版）")),
        (&judge.id, "都不错"),
    ]);
    let mut exec = exec_for(&store, &project.id);
    exec.start(6_000, &runner).unwrap();
    assert_eq!(exec.state.runs["merge"].state, NodeState::Failed);
    assert_eq!(exec.state.runs["merge"].attempt, 2, "a reply without a number is retried");
    let err = exec.state.runs["merge"].error.clone().unwrap();
    assert!(err.contains("did not name a candidate number"), "{err}");
    assert_eq!(retrying_events(&store, &project.id), 1);
    assert_eq!(
        runner.bot_ids().iter().filter(|b| **b == judge.id).count(),
        2,
        "the judge was asked once per attempt"
    );
    assert!(exec.state.failed);
}

// ---------------------------------------------------------------------------
// transform placeholders + branch_if dotted field
// ---------------------------------------------------------------------------

#[test]
fn transform_escapes_input_for_strings_and_embeds_json_values() {
    let dir = temp_dir("transform-escape");
    let store = Store::new(&dir);
    let project = scratch_project(&store, 2_000);
    let runner = ScriptRunner::new(vec![]);
    let run = |text: &str, template: &str| -> (Executor, serde_json::Value) {
        set_graph(
            &store,
            &project.id,
            Graph {
                nodes: vec![
                    node("in", NodeKind::InputText, json!({ "text": text })),
                    node("x", NodeKind::Transform, json!({ "template": template })),
                ],
                edges: vec![edge(("in", "out"), ("x", "in"))],
            },
        );
        let mut exec = exec_for(&store, &project.id);
        exec.start(3_000, &runner).unwrap();
        let out = exec.state.runs["x"].output.clone().unwrap();
        (exec, out)
    };

    // (a) {{in_str}} escapes quotes / newlines inside a JSON string literal
    let raw = "他说\"你好\"\n换行";
    let (exec, out) = run(raw, "{\"text\":\"{{in_str}}\"}");
    assert!(exec.state.completed, "{:?}", exec.state.runs["x"]);
    assert_eq!(out["out"]["text"], raw, "{out}");

    // (b) {{in_json}} embeds a JSON object as a value
    let (exec, out) = run("{\"a\":1,\"b\":[1,2]}", "{\"data\": {{in_json}}, \"src\": \"in\"}");
    assert!(exec.state.completed, "{:?}", exec.state.runs["x"]);
    assert_eq!(out["out"]["data"], json!({ "a": 1, "b": [1, 2] }), "{out}");
    assert_eq!(out["out"]["src"], "in");

    // (c) {{in_json}} on plain text yields a quoted JSON string
    let (exec, out) = run("hello \"world\"", "{\"v\": {{in_json}}}");
    assert!(exec.state.completed, "{:?}", exec.state.runs["x"]);
    assert_eq!(out["out"]["v"], "hello \"world\"", "{out}");

    // (d) legacy raw {{in}} still works in value position for numbers
    let (exec, out) = run("42", "{\"n\": {{in}}, \"src\": \"in\"}");
    assert!(exec.state.completed, "{:?}", exec.state.runs["x"]);
    assert_eq!(out["out"]["n"], 42, "{out}");
}

#[test]
fn branch_if_follows_a_dotted_field_path() {
    let dir = temp_dir("branch-dotted");
    let store = Store::new(&dir);
    let project = scratch_project(&store, 2_000);
    let raw = "{\"data\":{\"verdict\":\"yes\"}}";
    set_graph(
        &store,
        &project.id,
        Graph {
            nodes: vec![
                node("in", NodeKind::InputText, json!({ "text": raw })),
                node("br", NodeKind::BranchIf, json!({ "field": "data.verdict", "equals": "yes" })),
                node("t", NodeKind::OutputFile, json!({})),
                node("f", NodeKind::OutputFile, json!({})),
            ],
            edges: vec![
                edge(("in", "out"), ("br", "in")),
                edge(("br", "true"), ("t", "content")),
                edge(("br", "false"), ("f", "content")),
            ],
        },
    );
    let runner = ScriptRunner::new(vec![]);
    let mut exec = exec_for(&store, &project.id);
    exec.start(3_000, &runner).unwrap();
    assert_eq!(exec.state.runs["t"].state, NodeState::Done, "the dotted path matches");
    assert_eq!(exec.state.runs["f"].state, NodeState::Skipped, "the untaken branch is skipped");
    assert!(exec.state.completed);
    let text = std::fs::read_to_string(store.project_dir(&project.id).join("artifacts").join("t-1.md")).unwrap();
    assert_eq!(text, raw);
}

/// `transform` / `loop_map` substitute in ONE pass: a value that itself contains a token
/// (`{{in}}`, `{{item}}`, ...) is emitted literally instead of being expanded a second time.
#[test]
fn transform_and_loop_map_substitute_in_one_pass() {
    let dir = temp_dir("one-pass");
    let store = Store::new(&dir);
    let project = scratch_project(&store, 2_000);
    set_graph(
        &store,
        &project.id,
        Graph {
            nodes: vec![
                node("in", NodeKind::InputText, json!({ "text": "x{{in}}y" })),
                node(
                    "t",
                    NodeKind::Transform,
                    json!({ "template": "{\"a\":\"{{in_str}}\",\"b\":\"{{in}}\"}" }),
                ),
                node("out", NodeKind::OutputFile, json!({})),
            ],
            edges: vec![
                edge(("in", "out"), ("t", "in")),
                edge(("t", "out"), ("out", "content")),
            ],
        },
    );
    let runner = ScriptRunner::new(vec![]);
    let mut exec = exec_for(&store, &project.id);
    exec.start(3_000, &runner).unwrap();
    assert!(exec.state.completed, "{:?}", exec.state.runs["t"]);
    let out = exec.state.runs["t"].output.clone().unwrap()["out"].clone();
    assert_eq!(out["a"], "x{{in}}y", "{{in_str}} is not re-expanded: {out}");
    assert_eq!(out["b"], "x{{in}}y", "{{in}} is not re-expanded: {out}");

    // loop_map: an item containing `{{item}}` stays literal
    let loop_proj = scratch_project(&store, 2_100);
    set_graph(
        &store,
        &loop_proj.id,
        Graph {
            nodes: vec![
                node("list", NodeKind::InputText, json!({ "text": "[\"a{{item}}b\", \"plain\"]" })),
                node("x", NodeKind::Transform, json!({})),
                node("lp", NodeKind::LoopMap, json!({ "template": "{{index}}:{{item}}" })),
            ],
            edges: vec![
                edge(("list", "out"), ("x", "in")),
                edge(("x", "out"), ("lp", "list")),
            ],
        },
    );
    let mut lexec = exec_for(&store, &loop_proj.id);
    lexec.start(4_000, &runner).unwrap();
    assert!(lexec.state.completed, "{:?}", lexec.state.runs["lp"]);
    let items = lexec.state.runs["lp"].output.clone().unwrap()["out"].clone();
    assert_eq!(items, json!(["0:a{{item}}b", "1:plain"]));
}

/// A nested `subgraph` executor (`persist = false`) must not read or clear the child project's
/// own `cancel.flag`: that request belongs to the child's own run, not to this nested evaluation.
#[test]
fn subgraph_ignores_and_preserves_the_childs_cancel_flag() {
    let dir = temp_dir("subgraph-flag");
    let store = Store::new(&dir);
    let child = scratch_project(&store, 2_000);
    set_graph(
        &store,
        &child.id,
        Graph {
            nodes: vec![
                node("in", NodeKind::InputText, json!({ "text": "world" })),
                node("x", NodeKind::Transform, json!({ "template": "{\"msg\":\"hello {{in}}\"}" })),
            ],
            edges: vec![edge(("in", "out"), ("x", "in"))],
        },
    );
    store.request_cancel(&child.id).unwrap();

    let parent = scratch_project(&store, 2_100);
    set_graph(
        &store,
        &parent.id,
        Graph {
            nodes: vec![node("sg", NodeKind::Subgraph, json!({ "projectId": child.id }))],
            edges: vec![],
        },
    );
    let runner = ScriptRunner::new(vec![]);
    let mut exec = exec_for(&store, &parent.id);
    exec.start(3_000, &runner).unwrap();
    assert!(exec.state.completed, "{:?}", exec.state.runs["sg"]);
    let sg = exec.state.runs["sg"].output.clone().unwrap();
    assert_eq!(sg["out"], json!({ "msg": "hello world" }), "{sg}");
    assert!(
        store.cancel_requested(&child.id),
        "the nested executor consumed the child project's cancel flag"
    );
}
