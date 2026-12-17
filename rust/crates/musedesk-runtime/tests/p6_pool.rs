//! P6: multi-bot graph execution — `bot_pool` fan-out + merge nodes + branch/transform.
//!
//! Before P6 the executor only knew `InputText`/`OutputFile`/`BotChat`/`HumanGate`, so a canvas
//! graph like `in → bot_pool → merge_concat → out` validated but died at dispatch time. These
//! tests pin down the new contract:
//! - `BotPool` dispatches one `BotChat` request per configured bot (in declared order), each
//!   worker reply is written to `artifacts/<pool>-<bot>-<attempt>.md`, and the node output is the
//!   candidate array consumed by `merge_concat` / `merge_vote` / `merge_judge`;
//! - a partially failed pool still completes with the replies that landed; an all-failed pool
//!   fails the node (after the reducer's retry) and the project;
//! - fan-out charges the extra workers to the dispatch budget;
//! - `merge_concat` joins bodies, `merge_vote` picks the majority, `merge_judge` picks the reply
//!   that hits the most criteria keywords; `branch_if` only exposes the taken port (the other
//!   branch is `Skipped`); `transform` turns a template into JSON.

use musedesk_core::domain::{BotRole, Edge, Graph, Node, NodeKind, PortRef, ProjectStatus};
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
    let dir = std::env::temp_dir().join(format!("musedesk-p6-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Replies per bot id; unknown bots use `fallback`. Records `(node_id, bot_id)` per dispatch.
struct PoolRunner {
    calls: RefCell<Vec<(String, String)>>,
    /// `(bot_id, prompt)` per dispatch, plus the request kind the executor used.
    prompts: RefCell<Vec<(String, String)>>,
    kinds: RefCell<Vec<NodeKind>>,
    replies: BTreeMap<String, Result<String, String>>,
    fallback: String,
}

impl PoolRunner {
    fn new(replies: Vec<(&str, Result<&str, &str>)>, fallback: &str) -> Self {
        Self {
            calls: RefCell::new(Vec::new()),
            prompts: RefCell::new(Vec::new()),
            kinds: RefCell::new(Vec::new()),
            replies: replies
                .into_iter()
                .map(|(k, v)| (k.to_string(), v.map(str::to_string).map_err(str::to_string)))
                .collect(),
            fallback: fallback.to_string(),
        }
    }

    fn calls(&self) -> Vec<(String, String)> {
        self.calls.borrow().clone()
    }

    fn bot_ids(&self) -> Vec<String> {
        self.calls.borrow().iter().map(|(_, b)| b.clone()).collect()
    }
}

impl NodeRunner for PoolRunner {
    fn run(&self, req: &NodeRequest) -> Result<NodeOutput, String> {
        let bot = req.bot_id.clone().unwrap_or_default();
        self.calls
            .borrow_mut()
            .push((req.node_id.clone(), bot.clone()));
        self.prompts
            .borrow_mut()
            .push((bot.clone(), req.prompt.clone().unwrap_or_default()));
        self.kinds.borrow_mut().push(req.kind);
        match self.replies.get(&bot) {
            Some(Ok(text)) => Ok(NodeOutput::reply(text.clone())),
            Some(Err(e)) => Err(e.clone()),
            None => Ok(NodeOutput::reply(self.fallback.clone())),
        }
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

fn project_draft(members: Vec<String>) -> ProjectDraft {
    ProjectDraft {
        name: "P6 多 Bot".into(),
        brief: "写 README".into(),
        goal: String::new(),
        member_bot_ids: members,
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
        from: PortRef { node: from.0.into(), port: from.1.into() },
        to: PortRef { node: to.0.into(), port: to.1.into() },
    }
}

fn reply(body: &str) -> String {
    format!("{body}\n\n## ARTIFACT\n- status: DONE\n")
}

/// in → pool(botIds) → merge(kind) → out. `task` is the InputText text, which also keys the
/// content-addressed cache — two runs with the same task reuse the pool's candidates.
fn pool_graph(
    bot_ids: &[String],
    merge: NodeKind,
    merge_config: serde_json::Value,
    task: &str,
) -> Graph {
    let ids: Vec<serde_json::Value> = bot_ids.iter().map(|b| json!(b)).collect();
    Graph {
        nodes: vec![
            node("in", NodeKind::InputText, json!({ "text": task })),
            node("pool", NodeKind::BotPool, json!({ "botIds": ids })),
            node("merge", merge, merge_config),
            node("out", NodeKind::OutputFile, json!({})),
        ],
        edges: vec![
            edge(("in", "out"), ("pool", "task")),
            edge(("pool", "out"), ("merge", "candidates")),
            edge(("merge", "out"), ("out", "content")),
        ],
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

fn artifact_names(store: &Store, project_id: &str) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(store.project_dir(project_id).join("artifacts"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    out.sort();
    out
}

fn artifact_text(store: &Store, project_id: &str, name: &str) -> String {
    std::fs::read_to_string(store.project_dir(project_id).join("artifacts").join(name)).unwrap()
}

// ---------------------------------------------------------------------------

#[test]
fn pool_fans_out_to_every_bot_then_concat_writes_one_artifact() {
    let dir = temp_dir("fanout");
    let store = Store::new(&dir);
    let b1 = create_bot(&store, bot_draft("主程", BotRole::Lead), 1_000).unwrap();
    let b2 = create_bot(&store, bot_draft("评审", BotRole::Reviewer), 1_001).unwrap();
    let project = create_project(&store, project_draft(vec![b1.id.clone()]), 2_000).unwrap();
    set_graph(&store, &project.id, pool_graph(&[b1.id.clone(), b2.id.clone()], NodeKind::MergeConcat, json!({}), "写一份 README"));

    let runner = PoolRunner::new(
        vec![(&b1.id, Ok(&reply("甲的方案"))), (&b2.id, Ok(&reply("乙的方案")))],
        "unused",
    );
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(3_000, &runner).unwrap();

    // one dispatch per bot, in declared order, all for the pool node
    let calls = runner.calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(calls.iter().all(|(n, _)| n == "pool"), "{calls:?}");
    assert_eq!(runner.bot_ids(), vec![b1.id.clone(), b2.id.clone()]);
    // every worker is dispatched as a plain BotChat (that is what the webview runner accepts)
    assert!(
        runner.kinds.borrow().iter().all(|k| *k == NodeKind::BotChat),
        "{:?}",
        runner.kinds.borrow()
    );
    // and each worker gets *its own* bot prompt: own role card + the pool's task text
    let prompts = runner.prompts.borrow().clone();
    assert!(prompts[0].1.contains("你是主程"), "{}", prompts[0].1);
    assert!(prompts[1].1.contains("你是评审"), "{}", prompts[1].1);
    assert!(prompts[0].1.contains("写一份 README"), "{}", prompts[0].1);
    assert!(prompts[1].1.contains("写一份 README"), "{}", prompts[1].1);
    assert_eq!(exec.state.runs["pool"].state, NodeState::Done);

    // pool output = candidate array on `out`
    let out = exec.state.runs["pool"].output.clone().unwrap();
    assert_eq!(out["ok"], 2);
    assert_eq!(out["failed"], 0);
    let cands = out["out"].as_array().unwrap();
    assert_eq!(cands.len(), 2);
    assert_eq!(cands[0]["botId"], json!(b1.id));
    assert_eq!(cands[0]["status"], "done");
    assert_eq!(cands[0]["text"], "甲的方案");
    assert_eq!(cands[1]["botId"], json!(b2.id));

    // merge_concat joined both bodies, and the sink artifact has both
    assert_eq!(exec.state.runs["merge"].state, NodeState::Done);
    assert_eq!(
        exec.state.runs["merge"].output.as_ref().unwrap()["out"],
        "甲的方案\n\n乙的方案"
    );
    assert_eq!(exec.state.runs["out"].state, NodeState::Done);
    let text = artifact_text(&store, &project.id, "out-1.md");
    assert!(text.contains("甲的方案") && text.contains("乙的方案"), "{text}");
    assert!(exec.state.completed);
    assert_eq!(load_project(&store, &project.id).unwrap().status, ProjectStatus::Completed);

    // one artifact per worker, tagged with the bot id
    let arts = artifact_names(&store, &project.id);
    assert!(arts.contains(&format!("pool-{}-1.md", b1.id)), "{arts:?}");
    assert!(arts.contains(&format!("pool-{}-1.md", b2.id)), "{arts:?}");

    // events: one node.pool_worker per bot, carrying the bot id
    let evs = store.read_events(&project.id).unwrap();
    let workers: Vec<_> = evs.iter().filter(|e| e.kind == "node.pool_worker").collect();
    assert_eq!(workers.len(), 2, "{workers:?}");
    assert_eq!(workers[0].bot_id.as_deref(), Some(b1.id.as_str()));
    assert_eq!(workers[1].bot_id.as_deref(), Some(b2.id.as_str()));
    assert!(workers[0].text.as_deref().unwrap().starts_with("done"));

    // dispatch budget: 4 nodes + 1 extra worker = 5
    assert_eq!(exec.state.dispatches, 5, "pool charges every extra worker");
}

#[test]
fn pool_partial_failure_keeps_the_replies_that_landed() {
    let dir = temp_dir("partial");
    let store = Store::new(&dir);
    let b1 = create_bot(&store, bot_draft("主程", BotRole::Lead), 1_000).unwrap();
    let b2 = create_bot(&store, bot_draft("评审", BotRole::Reviewer), 1_001).unwrap();
    let project = create_project(&store, project_draft(vec![b1.id.clone()]), 2_000).unwrap();
    set_graph(&store, &project.id, pool_graph(&[b1.id.clone(), b2.id.clone()], NodeKind::MergeConcat, json!({}), "写一份 README"));

    let runner = PoolRunner::new(
        vec![(&b1.id, Ok(&reply("甲成功"))), (&b2.id, Err("「评审」回复超时"))],
        "unused",
    );
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(3_000, &runner).unwrap();

    assert_eq!(exec.state.runs["pool"].state, NodeState::Done, "one survivor is enough");
    let out = exec.state.runs["pool"].output.clone().unwrap();
    assert_eq!(out["ok"], 1);
    assert_eq!(out["failed"], 1);
    let cands = out["out"].as_array().unwrap();
    assert_eq!(cands[1]["status"], "failed");
    assert!(cands[1]["error"].as_str().unwrap().contains("超时"));
    assert_eq!(cands[1]["text"], "");

    // the merge only sees the survivor, and the project still completes
    assert_eq!(
        exec.state.runs["merge"].output.as_ref().unwrap()["out"],
        "甲成功"
    );
    assert!(exec.state.completed);
    assert_eq!(load_project(&store, &project.id).unwrap().status, ProjectStatus::Completed);
    // no artifact for the failed worker
    let arts = artifact_names(&store, &project.id);
    assert!(arts.contains(&format!("pool-{}-1.md", b1.id)), "{arts:?}");
    assert!(!arts.contains(&format!("pool-{}-1.md", b2.id)), "{arts:?}");
    let evs = store.read_events(&project.id).unwrap();
    let failed_ev = evs
        .iter()
        .find(|e| e.kind == "node.pool_worker" && e.bot_id.as_deref() == Some(b2.id.as_str()))
        .unwrap();
    assert!(failed_ev.text.as_deref().unwrap().starts_with("failed"));
}

#[test]
fn pool_all_failed_fails_the_node_after_retry_and_fails_the_project() {
    let dir = temp_dir("allfail");
    let store = Store::new(&dir);
    let b1 = create_bot(&store, bot_draft("主程", BotRole::Lead), 1_000).unwrap();
    let b2 = create_bot(&store, bot_draft("评审", BotRole::Reviewer), 1_001).unwrap();
    let project = create_project(&store, project_draft(vec![b1.id.clone()]), 2_000).unwrap();
    set_graph(&store, &project.id, pool_graph(&[b1.id.clone(), b2.id.clone()], NodeKind::MergeConcat, json!({}), "写一份 README"));

    let runner = PoolRunner::new(
        vec![(&b1.id, Err("boom-1")), (&b2.id, Err("boom-2"))],
        "unused",
    );
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(3_000, &runner).unwrap();

    // max_attempts = 2 -> the whole pool is retried once (2 bots x 2 attempts)
    assert_eq!(runner.calls().len(), 4, "{:?}", runner.calls());
    assert_eq!(exec.state.runs["pool"].state, NodeState::Failed);
    let err = exec.state.runs["pool"].error.clone().unwrap();
    assert!(err.contains("all 2 worker(s) failed"), "{err}");
    assert!(err.contains("boom-1") && err.contains("boom-2"), "{err}");
    // downstream never ran
    assert_eq!(exec.state.runs["merge"].state, NodeState::Skipped);
    assert_eq!(exec.state.runs["out"].state, NodeState::Skipped);
    assert!(exec.state.failed);
    assert_eq!(load_project(&store, &project.id).unwrap().status, ProjectStatus::Failed);
}

#[test]
fn pool_vote_picks_the_majority_and_judge_picks_by_criteria() {
    let dir = temp_dir("vote-judge");
    let store = Store::new(&dir);
    let b1 = create_bot(&store, bot_draft("甲", BotRole::Worker), 1_000).unwrap();
    let b2 = create_bot(&store, bot_draft("乙", BotRole::Worker), 1_001).unwrap();
    let b3 = create_bot(&store, bot_draft("丙", BotRole::Judge), 1_002).unwrap();
    let ids = vec![b1.id.clone(), b2.id.clone(), b3.id.clone()];
    let project = create_project(&store, project_draft(ids.clone()), 2_000).unwrap();

    // --- vote: two bots agree on X, one says Y
    set_graph(&store, &project.id, pool_graph(&ids, NodeKind::MergeVote, json!({}), "投票：选一个方案"));
    let runner = PoolRunner::new(
        vec![
            (&b1.id, Ok(&reply("方案X"))),
            (&b2.id, Ok(&reply("方案Y"))),
            (&b3.id, Ok(&reply("方案X"))),
        ],
        "unused",
    );
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(3_000, &runner).unwrap();
    assert!(exec.state.completed);
    let voted = exec.state.runs["merge"].output.as_ref().unwrap()["out"].clone();
    assert_eq!(voted["winner"], "方案X");
    assert_eq!(voted["count"], 2);
    assert_eq!(voted["total"], 3);
    assert_eq!(voted["tally"].as_array().unwrap().len(), 2);

    // --- judge: criteria keywords decide; the reply mentioning both wins
    set_graph(
        &store,
        &project.id,
        pool_graph(&ids, NodeKind::MergeJudge, json!({ "criteria": "性能,安全" }), "评审：挑一份方案"),
    );
    let runner = PoolRunner::new(
        vec![
            (&b1.id, Ok(&reply("这套方案只谈性能"))),
            (&b2.id, Ok(&reply("这套方案谈性能和安全"))),
            (&b3.id, Ok(&reply("这套方案什么都不谈"))),
        ],
        "unused",
    );
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(4_000, &runner).unwrap();
    assert!(exec.state.completed);
    let judged = exec.state.runs["merge"].output.clone().unwrap();
    assert_eq!(judged["out"], "这套方案谈性能和安全");
    assert_eq!(judged["score"], 2);
    assert_eq!(judged["keywords"], json!(["性能", "安全"]));
    assert_eq!(
        judged["scores"],
        json!([
            { "botId": b1.id, "score": 1 },
            { "botId": b2.id, "score": 2 },
            { "botId": b3.id, "score": 0 },
        ])
    );
}

#[test]
fn pool_cache_hits_on_a_rerun_and_member_fallback_when_bot_ids_is_empty() {
    let dir = temp_dir("cache-fallback");
    let store = Store::new(&dir);
    let b1 = create_bot(&store, bot_draft("主程", BotRole::Lead), 1_000).unwrap();
    let b2 = create_bot(&store, bot_draft("评审", BotRole::Reviewer), 1_001).unwrap();
    // project members = both bots, but the pool node has no explicit botIds
    let project = create_project(
        &store,
        project_draft(vec![b1.id.clone(), b2.id.clone()]),
        2_000,
    )
    .unwrap();
    set_graph(&store, &project.id, pool_graph(&[], NodeKind::MergeConcat, json!({}), "写一份 README"));

    let runner = PoolRunner::new(
        vec![(&b1.id, Ok(&reply("甲"))), (&b2.id, Ok(&reply("乙")))],
        "unused",
    );
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(3_000, &runner).unwrap();
    assert_eq!(runner.bot_ids(), vec![b1.id.clone(), b2.id.clone()], "falls back to project members");
    assert!(exec.state.completed);

    // add an unrelated sink: the pool + merge + out are content-addressed, so the rerun is a pure
    // cache hit and no worker is dispatched again
    let mut graph = load_project(&store, &project.id).unwrap().graph;
    graph.nodes.push(node("out2", NodeKind::OutputFile, json!({})));
    graph.edges.push(edge(("merge", "out"), ("out2", "content")));
    set_graph(&store, &project.id, graph);

    let runner2 = PoolRunner::new(vec![], "should-not-be-called");
    let mut exec2 = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec2.start(4_000, &runner2).unwrap();
    assert!(runner2.calls().is_empty(), "{:?}", runner2.calls());
    assert_eq!(exec2.state.runs["pool"].state, NodeState::Done);
    assert_eq!(exec2.state.runs["out2"].state, NodeState::Done);
    assert!(exec2.state.completed);
}

#[test]
fn branch_if_exposes_only_the_taken_port_and_transform_parses_json() {
    let dir = temp_dir("branch-xform");
    let store = Store::new(&dir);
    let b1 = create_bot(&store, bot_draft("主程", BotRole::Lead), 1_000).unwrap();
    let project = create_project(&store, project_draft(vec![b1.id.clone()]), 2_000).unwrap();

    let branch_graph = |text: &str| Graph {
        nodes: vec![
            node("in", NodeKind::InputText, json!({ "text": text })),
            node("if", NodeKind::BranchIf, json!({ "field": "", "equals": "go" })),
            node("yes", NodeKind::OutputFile, json!({})),
            node("no", NodeKind::OutputFile, json!({})),
        ],
        edges: vec![
            edge(("in", "out"), ("if", "in")),
            edge(("if", "true"), ("yes", "content")),
            edge(("if", "false"), ("no", "content")),
        ],
    };

    // taken = true
    set_graph(&store, &project.id, branch_graph("go"));
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(3_000, &PoolRunner::new(vec![], "unused")).unwrap();
    assert_eq!(exec.state.runs["if"].output.as_ref().unwrap(), &json!({ "true": "go" }));
    assert_eq!(exec.state.runs["yes"].state, NodeState::Done);
    assert_eq!(exec.state.runs["no"].state, NodeState::Skipped);
    assert!(exec.state.completed);

    // taken = false
    set_graph(&store, &project.id, branch_graph("stop"));
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(4_000, &PoolRunner::new(vec![], "unused")).unwrap();
    assert_eq!(exec.state.runs["if"].output.as_ref().unwrap(), &json!({ "false": "stop" }));
    assert_eq!(exec.state.runs["no"].state, NodeState::Done);
    assert_eq!(exec.state.runs["yes"].state, NodeState::Skipped);

    // transform: template → JSON
    let xform_graph = Graph {
        nodes: vec![
            node("in", NodeKind::InputText, json!({ "text": "42" })),
            node("x", NodeKind::Transform, json!({ "template": "{\"n\": {{in}}, \"src\": \"in\"}" })),
        ],
        edges: vec![edge(("in", "out"), ("x", "in"))],
    };
    set_graph(&store, &project.id, xform_graph);
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(5_000, &PoolRunner::new(vec![], "unused")).unwrap();
    assert_eq!(exec.state.runs["x"].state, NodeState::Done);
    assert_eq!(
        exec.state.runs["x"].output.as_ref().unwrap()["out"],
        json!({ "n": 42, "src": "in" })
    );
}
