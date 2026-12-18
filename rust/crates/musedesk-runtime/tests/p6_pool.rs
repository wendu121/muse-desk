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

// ---------------------------------------------------------------------------
// Review fixes (F1–F6): partial results must not be cached, an overrun budget must be
// resumable, empty bodies must still reach the merge, bad config must be rejected loudly.
// ---------------------------------------------------------------------------

/// F1: a pool that lost a worker is a degraded result — it must not be cached, otherwise the
/// missing bot stays missing on every rerun (same cache key) and can never be retried.
#[test]
fn partial_pool_failure_is_not_cached_so_a_rerun_retries_every_worker() {
    let dir = temp_dir("partial-nocache");
    let store = Store::new(&dir);
    let b1 = create_bot(&store, bot_draft("主程", BotRole::Lead), 1_000).unwrap();
    let b2 = create_bot(&store, bot_draft("评审", BotRole::Reviewer), 1_001).unwrap();
    let project = create_project(&store, project_draft(vec![b1.id.clone()]), 2_000).unwrap();
    set_graph(
        &store,
        &project.id,
        pool_graph(&[b1.id.clone(), b2.id.clone()], NodeKind::MergeConcat, json!({}), "写一份 README"),
    );

    // run 1: b2 times out
    let runner1 = PoolRunner::new(
        vec![(&b1.id, Ok(&reply("甲"))), (&b2.id, Err("「评审」回复超时"))],
        "unused",
    );
    let mut exec1 = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec1.start(3_000, &runner1).unwrap();
    let out1 = exec1.state.runs["pool"].output.clone().unwrap();
    assert_eq!(out1["ok"], 1);
    assert_eq!(out1["failed"], 1);
    assert!(exec1.state.completed);

    // force a fresh run (a graph edit drops state.json but keeps cache.json)
    let mut graph = load_project(&store, &project.id).unwrap().graph;
    graph.nodes.push(node("out2", NodeKind::OutputFile, json!({})));
    graph.edges.push(edge(("merge", "out"), ("out2", "content")));
    set_graph(&store, &project.id, graph);

    // run 2: both bots answer -> the pool must be dispatched again, not served from cache
    let runner2 = PoolRunner::new(
        vec![(&b1.id, Ok(&reply("甲"))), (&b2.id, Ok(&reply("乙")))],
        "unused",
    );
    let mut exec2 = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec2.start(4_000, &runner2).unwrap();
    assert_eq!(
        runner2.bot_ids(),
        vec![b1.id.clone(), b2.id.clone()],
        "a partially failed pool must be retried on the next run, not replayed from cache"
    );
    let out2 = exec2.state.runs["pool"].output.clone().unwrap();
    assert_eq!(out2["ok"], 2);
    assert_eq!(out2["failed"], 0);
    assert_eq!(
        exec2.state.runs["merge"].output.as_ref().unwrap()["out"],
        "甲\n\n乙"
    );
    assert!(exec2.state.completed);

    // control: the now-complete pool *is* cached, so a third run dispatches nobody
    let mut graph = load_project(&store, &project.id).unwrap().graph;
    graph.nodes.push(node("out3", NodeKind::OutputFile, json!({})));
    graph.edges.push(edge(("merge", "out"), ("out3", "content")));
    set_graph(&store, &project.id, graph);
    let runner3 = PoolRunner::new(vec![], "should-not-be-called");
    let mut exec3 = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec3.start(5_000, &runner3).unwrap();
    assert!(runner3.calls().is_empty(), "{:?}", runner3.calls());
    assert!(exec3.state.completed);
}

/// F2: a pool that overruns `max_dispatches` pauses the project, and an explicit `resume`
/// grants another budget window so the project can actually finish (before the fix the resume
/// re-tripped the same gate and the project stayed `Paused` forever).
#[test]
fn pool_overrunning_the_budget_pauses_and_resume_grants_another_window() {
    let dir = temp_dir("budget-resume");
    let store = Store::new(&dir);
    let mut ids = Vec::new();
    for (i, name) in ["甲", "乙", "丙", "丁"].iter().enumerate() {
        ids.push(create_bot(&store, bot_draft(name, BotRole::Worker), 1_000 + i as i64).unwrap().id);
    }
    let project = create_project(&store, project_draft(vec![ids[0].clone()]), 2_000).unwrap();
    set_graph(&store, &project.id, pool_graph(&ids, NodeKind::MergeConcat, json!({}), "写一份 README"));
    // 4 nodes + 3 extra workers = 7 dispatches; cap it at 3 so the fan-out overruns the budget
    update_project(
        &store,
        &project.id,
        ProjectPatch { max_dispatches: Some(3), ..Default::default() },
        2_100,
    )
    .unwrap();

    let runner = PoolRunner::new(vec![], &reply("同一份"));
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(3_000, &runner).unwrap();
    assert!(exec.state.paused, "the fan-out pushed dispatches past the cap");
    assert_eq!(exec.state.dispatches, 5, "in(1) + pool(1) + 3 extra workers");
    assert_eq!(exec.state.runs["pool"].state, NodeState::Done);
    assert_eq!(exec.state.runs["merge"].state, NodeState::Idle, "merge never got a dispatch");
    assert!(!exec.state.completed);
    assert_eq!(load_project(&store, &project.id).unwrap().status, ProjectStatus::Paused);
    let evs = store.read_events(&project.id).unwrap();
    assert!(evs.iter().any(|e| e.kind == "project.budget_exhausted"), "{evs:?}");

    // resume -> one more window of 3 -> merge + out run, nobody is re-dispatched to a bot
    exec.resume(4_000, &runner).unwrap();
    assert_eq!(exec.state.max_dispatches, 8, "dispatches(5) + window(3)");
    assert!(!exec.state.paused);
    assert!(exec.state.completed, "the resumed project finishes");
    assert_eq!(exec.state.runs["merge"].state, NodeState::Done);
    assert_eq!(exec.state.runs["out"].state, NodeState::Done);
    assert_eq!(runner.calls().len(), 4, "the pool itself is not re-run by resume");
    assert_eq!(load_project(&store, &project.id).unwrap().status, ProjectStatus::Completed);
    let evs = store.read_events(&project.id).unwrap();
    let ext = evs.iter().find(|e| e.kind == "project.budget_extended").unwrap();
    assert_eq!(ext.text.as_deref(), Some("max_dispatches 3 -> 8"));

    // the raised cap survives an executor restart (state.json reload must not shrink it back)
    let mut exec2 = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    assert_eq!(exec2.state.max_dispatches, 8);
    assert_eq!(exec2.state.budget_window, 3);
    let _ = &mut exec2;
}

/// F3: a bot that only answers with an `## ARTIFACT` block has an empty body — the pool keeps the
/// raw reply as the candidate text so `merge_concat` does not fail with `no usable candidates`.
#[test]
fn pool_worker_with_empty_body_falls_back_to_the_raw_reply() {
    let dir = temp_dir("empty-body");
    let store = Store::new(&dir);
    let b1 = create_bot(&store, bot_draft("甲", BotRole::Worker), 1_000).unwrap();
    let b2 = create_bot(&store, bot_draft("乙", BotRole::Worker), 1_001).unwrap();
    let project = create_project(&store, project_draft(vec![b1.id.clone()]), 2_000).unwrap();
    set_graph(
        &store,
        &project.id,
        pool_graph(&[b1.id.clone(), b2.id.clone()], NodeKind::MergeConcat, json!({}), "写一份 README"),
    );

    let bare = "## ARTIFACT\n- status: DONE\n- files: README.md\n";
    let runner = PoolRunner::new(vec![(&b1.id, Ok(bare)), (&b2.id, Ok(bare))], "unused");
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(3_000, &runner).unwrap();

    let out = exec.state.runs["pool"].output.clone().unwrap();
    assert_eq!(out["ok"], 2);
    assert_eq!(out["failed"], 0);
    let cands = out["out"].as_array().unwrap();
    assert!(
        cands[0]["text"].as_str().unwrap().contains("## ARTIFACT"),
        "empty body falls back to the raw reply: {}",
        cands[0]
    );
    assert_eq!(exec.state.runs["merge"].state, NodeState::Done, "the merge has usable candidates");
    let merged = exec.state.runs["merge"].output.as_ref().unwrap()["out"].as_str().unwrap();
    assert!(merged.contains("## ARTIFACT"), "{merged}");
    assert!(exec.state.completed);
}

/// F4 / F6: `config.botIds` of the wrong type is a loud config error (no silent fallback to the
/// project members), and unknown/disabled bots are not charged to the dispatch budget.
#[test]
fn pool_rejects_bad_bot_ids_and_charges_only_dispatched_workers() {
    let dir = temp_dir("bad-ids");
    let store = Store::new(&dir);
    let b1 = create_bot(&store, bot_draft("甲", BotRole::Worker), 1_000).unwrap();
    let b2 = create_bot(&store, bot_draft("乙", BotRole::Worker), 1_001).unwrap();
    let project = create_project(&store, project_draft(vec![b1.id.clone(), b2.id.clone()]), 2_000).unwrap();

    // (a) botIds as a string -> config error, no worker dispatched, node fails
    let mut bad = pool_graph(&[b1.id.clone()], NodeKind::MergeConcat, json!({}), "写一份 README");
    bad.nodes.iter_mut().find(|n| n.id == "pool").unwrap().config = json!({ "botIds": b1.id });
    set_graph(&store, &project.id, bad);
    let runner = PoolRunner::new(vec![], &reply("不该被调用"));
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(3_000, &runner).unwrap();
    assert!(runner.calls().is_empty(), "{:?}", runner.calls());
    assert_eq!(exec.state.runs["pool"].state, NodeState::Failed);
    let err = exec.state.runs["pool"].error.clone().unwrap();
    assert!(err.contains("must be an array of bot ids"), "{err}");
    assert!(exec.state.failed);

    // (b) one enabled bot + one unknown id: 1 worker dispatched -> 4 dispatches total (no extra)
    let mut mixed = pool_graph(&[b1.id.clone(), "bot-does-not-exist".to_string()], NodeKind::MergeConcat, json!({}), "写一份 README");
    mixed.nodes.iter_mut().find(|n| n.id == "pool").unwrap().config =
        json!({ "botIds": [b1.id, "bot-does-not-exist"] });
    set_graph(&store, &project.id, mixed.clone());
    let runner = PoolRunner::new(vec![(&b1.id, Ok(&reply("甲"))), ("bot-does-not-exist", Err("x"))], "unused");
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(4_000, &runner).unwrap();
    assert_eq!(runner.calls().len(), 1, "only the enabled, known bot is dispatched");
    let out = exec.state.runs["pool"].output.clone().unwrap();
    assert_eq!(out["ok"], 1);
    assert_eq!(out["failed"], 1);
    assert_eq!(out["out"][1]["status"], "failed");
    assert!(out["out"][1]["error"].as_str().unwrap().contains("unknown bot"));
    assert_eq!(exec.state.dispatches, 4, "in + pool + merge + out, no charge for the unknown bot");
    assert!(exec.state.completed);

    // (c) disabled bot: same — a failed candidate, no dispatch, no budget charge
    let mut disabled = mixed.clone();
    disabled.nodes.iter_mut().find(|n| n.id == "pool").unwrap().config = json!({ "botIds": [b1.id, b2.id] });
    set_graph(&store, &project.id, disabled);
    update_bot(
        &store,
        &b2.id,
        BotPatch { enabled: Some(false), ..Default::default() },
        4_500,
    )
    .unwrap();
    let runner = PoolRunner::new(vec![(&b1.id, Ok(&reply("甲")))], "unused");
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(5_000, &runner).unwrap();
    assert_eq!(runner.bot_ids(), vec![b1.id.clone()]);
    let out = exec.state.runs["pool"].output.clone().unwrap();
    assert_eq!(out["failed"], 1);
    assert!(out["out"][1]["error"].as_str().unwrap().contains("is disabled"));
    assert_eq!(exec.state.dispatches, 4);
    assert!(exec.state.completed);
}

/// F11: single-character criteria keywords are dropped — as substrings they match nearly every
/// reply (`a` is inside `banana`) and drown out the real keyword.
#[test]
fn judge_ignores_single_character_keywords() {
    let dir = temp_dir("judge-1char");
    let store = Store::new(&dir);
    let b1 = create_bot(&store, bot_draft("甲", BotRole::Worker), 1_000).unwrap();
    let b2 = create_bot(&store, bot_draft("乙", BotRole::Worker), 1_001).unwrap();
    let ids = vec![b1.id.clone(), b2.id.clone()];
    let project = create_project(&store, project_draft(ids.clone()), 2_000).unwrap();
    set_graph(
        &store,
        &project.id,
        pool_graph(&ids, NodeKind::MergeJudge, json!({ "criteria": "a,性能" }), "评审：挑一份方案"),
    );
    let runner = PoolRunner::new(
        vec![(&b1.id, Ok(&reply("banana"))), (&b2.id, Ok(&reply("这套方案性能很好")))],
        "unused",
    );
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(3_000, &runner).unwrap();
    assert!(exec.state.completed);
    let judged = exec.state.runs["merge"].output.clone().unwrap();
    assert_eq!(judged["keywords"], json!(["性能"]), "single-character keywords are dropped");
    assert_eq!(judged["out"], "这套方案性能很好", "{judged}");
    assert_eq!(judged["score"], 1);
}

/// R1: a reply with neither a body nor a raw text (an empty reply) is a failed worker, not a
/// `done` candidate with `text: ""` — so `ok` matches what the merges can actually use.
#[test]
fn pool_worker_with_an_empty_reply_is_a_failed_candidate() {
    let dir = temp_dir("empty-reply");
    let store = Store::new(&dir);
    let b1 = create_bot(&store, bot_draft("甲", BotRole::Worker), 1_000).unwrap();
    let b2 = create_bot(&store, bot_draft("乙", BotRole::Worker), 1_001).unwrap();
    let ids = vec![b1.id.clone(), b2.id.clone()];
    let project = create_project(&store, project_draft(ids.clone()), 2_000).unwrap();
    set_graph(
        &store,
        &project.id,
        pool_graph(&ids, NodeKind::MergeConcat, json!({}), "写一份 README"),
    );

    // (a) one bot returns "" -> failed candidate; the other one still completes the merge
    let runner = PoolRunner::new(vec![(&b1.id, Ok("")), (&b2.id, Ok(&reply("乙的方案")))], "unused");
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(3_000, &runner).unwrap();
    let out = exec.state.runs["pool"].output.clone().unwrap();
    assert_eq!(out["ok"], 1);
    assert_eq!(out["failed"], 1);
    assert_eq!(out["out"][0]["status"], "failed");
    assert_eq!(out["out"][0]["error"], "empty reply");
    assert_eq!(out["out"][0]["text"], "");
    assert_eq!(
        exec.state.runs["merge"].output.as_ref().unwrap()["out"],
        "乙的方案"
    );
    let evs = store.read_events(&project.id).unwrap();
    assert!(
        evs.iter()
            .any(|e| e.kind == "node.pool_worker" && e.text.as_deref() == Some("failed: empty reply")),
        "{evs:?}"
    );
    assert!(exec.state.completed);

    // (b) every bot returns whitespace -> the pool fails after retry (no empty candidate leaks out)
    set_graph(
        &store,
        &project.id,
        pool_graph(&ids, NodeKind::MergeConcat, json!({}), "再来一份"),
    );
    let runner = PoolRunner::new(vec![(&b1.id, Ok("")), (&b2.id, Ok("  \n "))], "unused");
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(4_000, &runner).unwrap();
    assert_eq!(exec.state.runs["pool"].state, NodeState::Failed);
    let err = exec.state.runs["pool"].error.clone().unwrap();
    assert!(err.contains("all 2 worker(s) failed"), "{err}");
    assert!(err.contains("empty reply"), "{err}");
    assert_eq!(runner.calls().len(), 4, "2 bots x 2 attempts");
    // R8: each retry re-fans-out the pool and charges `Fanout` again (pool 1 + extra 1 per
    // attempt) — pinned here so a change to retry accounting is visible: in(1) + 2 + 2 = 5
    assert_eq!(
        exec.state.dispatches, 5,
        "per-attempt accounting: in(1) + attempt1(1 pool + 1 extra) + attempt2(1 pool + 1 extra)"
    );
    assert!(exec.state.failed);
}

/// R2: the `criteria` port only wins when it actually carries text — a JSON object without
/// `out`/`text` (a Transform → HumanGate passthrough) falls back to `config.criteria` instead of
/// scoring every candidate 0; an object carrying `out` uses that text.
#[test]
fn judge_uses_config_criteria_when_the_port_object_has_no_text() {
    let dir = temp_dir("judge-criteria-port");
    let store = Store::new(&dir);
    let b1 = create_bot(&store, bot_draft("甲", BotRole::Worker), 1_000).unwrap();
    let b2 = create_bot(&store, bot_draft("乙", BotRole::Worker), 1_001).unwrap();
    let ids = vec![b1.id.clone(), b2.id.clone()];
    let project = create_project(&store, project_draft(ids.clone()), 2_000).unwrap();

    // in → xform(Json) → gate(Any→Any) → merge.criteria ; the gate is the only way a JSON object
    // can legally reach the Text-typed `criteria` port
    let graph_with = |template: &str, task: &str| {
        let mut g = pool_graph(
            &ids,
            NodeKind::MergeJudge,
            json!({ "criteria": "性能,安全" }),
            task,
        );
        g.nodes.push(node("xform", NodeKind::Transform, json!({ "template": template })));
        g.nodes.push(node("gate", NodeKind::HumanGate, json!({})));
        g.edges.push(edge(("in", "out"), ("xform", "in")));
        g.edges.push(edge(("xform", "out"), ("gate", "in")));
        g.edges.push(edge(("gate", "out"), ("merge", "criteria")));
        g
    };

    // (a) port object `{"verdict":"x"}` has no out/text -> config.criteria ("性能,安全") is used
    set_graph(&store, &project.id, graph_with("{\"verdict\":\"x\"}", "评审：挑一份方案"));
    let runner = PoolRunner::new(
        vec![
            (&b1.id, Ok(&reply("这套方案只谈性能"))),
            (&b2.id, Ok(&reply("这套方案什么都不谈"))),
        ],
        "unused",
    );
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(3_000, &runner).unwrap();
    assert_eq!(exec.state.runs["gate"].state, NodeState::WaitingHuman);
    assert_eq!(exec.state.runs["merge"].state, NodeState::Idle, "the gate holds the merge");
    exec.human_decision("gate", true, None, 3_500, &runner).unwrap();
    assert!(exec.state.completed);
    let judged = exec.state.runs["merge"].output.clone().unwrap();
    assert_eq!(
        judged["keywords"],
        json!(["性能", "安全"]),
        "falls back to config.criteria: {judged}"
    );
    assert_eq!(judged["out"], "这套方案只谈性能");
    assert_eq!(judged["score"], 1);

    // (b) port object `{"out":"安全"}` carries text -> that wins over the config criteria
    set_graph(&store, &project.id, graph_with("{\"out\":\"安全\"}", "评审：再挑一份方案"));
    let runner = PoolRunner::new(
        vec![
            (&b1.id, Ok(&reply("这套方案只谈性能"))),
            (&b2.id, Ok(&reply("这套方案谈安全"))),
        ],
        "unused",
    );
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(4_000, &runner).unwrap();
    exec.human_decision("gate", true, None, 4_500, &runner).unwrap();
    assert!(exec.state.completed);
    let judged = exec.state.runs["merge"].output.clone().unwrap();
    assert_eq!(judged["keywords"], json!(["安全"]), "{judged}");
    assert_eq!(judged["out"], "这套方案谈安全");
    assert_eq!(judged["score"], 1);

    // (c) R9: port object `{"out":null,"text":"安全"}` — a null `out` falls through to `text`
    // instead of being treated as present-but-empty (which would have scored with config criteria)
    set_graph(&store, &project.id, graph_with("{\"out\":null,\"text\":\"安全\"}", "评审：第三份方案"));
    let runner = PoolRunner::new(
        vec![
            (&b1.id, Ok(&reply("这套方案只谈性能"))),
            (&b2.id, Ok(&reply("这套方案谈安全"))),
        ],
        "unused",
    );
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(5_000, &runner).unwrap();
    exec.human_decision("gate", true, None, 5_500, &runner).unwrap();
    assert!(exec.state.completed);
    let judged = exec.state.runs["merge"].output.clone().unwrap();
    assert_eq!(judged["keywords"], json!(["安全"]), "null out falls back to text: {judged}");
    assert_eq!(judged["out"], "这套方案谈安全");
    assert_eq!(judged["score"], 1);
}

/// R5: editing `project.max_dispatches` starts a new budget window on reload — the cap follows
/// the new budget (never below what was already dispatched), while an unedited project keeps a
/// cap that `Resume` had extended (see `pool_overrunning_the_budget_pauses_and_resume_...`).
#[test]
fn editing_the_project_budget_resets_the_window_on_reload() {
    let dir = temp_dir("budget-edit");
    let store = Store::new(&dir);
    let b1 = create_bot(&store, bot_draft("甲", BotRole::Worker), 1_000).unwrap();
    let b2 = create_bot(&store, bot_draft("乙", BotRole::Worker), 1_001).unwrap();
    let ids = vec![b1.id.clone(), b2.id.clone()];
    let project = create_project(&store, project_draft(ids.clone()), 2_000).unwrap();
    set_graph(
        &store,
        &project.id,
        pool_graph(&ids, NodeKind::MergeConcat, json!({}), "写一份 README"),
    );
    let runner = PoolRunner::new(vec![], &reply("同一份"));
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(3_000, &runner).unwrap();
    assert!(exec.state.completed);
    assert_eq!(exec.state.dispatches, 5, "in + pool + 1 extra worker + merge + out");
    assert_eq!(exec.state.budget_window, 24, "default window");

    // lowering the project budget 24 -> 8 takes effect on the next load (old cap was 24)
    update_project(
        &store,
        &project.id,
        ProjectPatch { max_dispatches: Some(8), ..Default::default() },
        3_500,
    )
    .unwrap();
    let exec2 = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    assert_eq!(exec2.state.budget_window, 8);
    assert_eq!(exec2.state.max_dispatches, 8, "the edited budget replaces the old cap");

    // lowering it below what was already dispatched never drops the cap below `dispatches`
    update_project(
        &store,
        &project.id,
        ProjectPatch { max_dispatches: Some(3), ..Default::default() },
        3_600,
    )
    .unwrap();
    let exec3 = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    assert_eq!(exec3.state.budget_window, 3);
    assert_eq!(exec3.state.max_dispatches, 5, "cap stays at the dispatches already spent");
}

/// R5b: raising the project budget after a `Resume` extended the cap keeps that headroom — the
/// cap is never re-based onto `dispatches` (which would shrink it and pause the project again).
#[test]
fn raising_the_project_budget_keeps_a_resumed_cap() {
    let dir = temp_dir("budget-raise");
    let store = Store::new(&dir);
    let mut ids = Vec::new();
    for (i, name) in ["甲", "乙", "丙", "丁"].iter().enumerate() {
        ids.push(create_bot(&store, bot_draft(name, BotRole::Worker), 1_000 + i as i64).unwrap().id);
    }
    let project = create_project(&store, project_draft(vec![ids[0].clone()]), 2_000).unwrap();
    set_graph(&store, &project.id, pool_graph(&ids, NodeKind::MergeConcat, json!({}), "写一份 README"));
    // 4 nodes + 3 extra workers = 7 dispatches; cap it at 3 so the fan-out overruns the budget
    update_project(
        &store,
        &project.id,
        ProjectPatch { max_dispatches: Some(3), ..Default::default() },
        2_100,
    )
    .unwrap();

    let runner = PoolRunner::new(vec![], &reply("同一份"));
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(3_000, &runner).unwrap();
    assert!(exec.state.paused);
    assert_eq!(exec.state.dispatches, 5, "in(1) + pool(1) + 3 extra workers");
    exec.resume(4_000, &runner).unwrap();
    assert_eq!(exec.state.max_dispatches, 8, "dispatches(5) + window(3)");
    assert_eq!(exec.state.budget_window, 3);
    assert!(exec.state.completed);

    // raise the budget 3 -> 4: the cap a Resume already extended (8) is kept, not re-based onto
    // `dispatches` (7) — which would be lower than the cap before the edit
    update_project(
        &store,
        &project.id,
        ProjectPatch { max_dispatches: Some(4), ..Default::default() },
        4_500,
    )
    .unwrap();
    let exec2 = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    assert_eq!(exec2.state.budget_window, 4, "the new window size is adopted");
    assert_eq!(exec2.state.max_dispatches, 8, "raising the budget never shrinks the cap");
}

/// R3 (coverage): a `transform` template that is not valid JSON is a deterministic evaluation
/// error — the node fails on its first attempt (no `node.retrying`, no second dispatch).
#[test]
fn transform_bad_template_fails_once_without_retry() {
    let dir = temp_dir("transform-bad");
    let store = Store::new(&dir);
    let b1 = create_bot(&store, bot_draft("甲", BotRole::Worker), 1_000).unwrap();
    let project = create_project(&store, project_draft(vec![b1.id.clone()]), 2_000).unwrap();
    let graph = Graph {
        nodes: vec![
            node("in", NodeKind::InputText, json!({ "text": "42" })),
            node("x", NodeKind::Transform, json!({ "template": "{not json" })),
        ],
        edges: vec![edge(("in", "out"), ("x", "in"))],
    };
    set_graph(&store, &project.id, graph);
    let runner = PoolRunner::new(vec![], "unused");
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(3_000, &runner).unwrap();
    assert_eq!(exec.state.runs["x"].state, NodeState::Failed);
    assert_eq!(exec.state.runs["x"].attempt, 1, "no retry attempt was started");
    assert!(
        exec.state.runs["x"].error.as_deref().unwrap().contains("not valid JSON"),
        "{:?}",
        exec.state.runs["x"].error
    );
    assert_eq!(exec.state.dispatches, 2, "in + transform only; the retry was not charged");
    let evs = store.read_events(&project.id).unwrap();
    assert!(!evs.iter().any(|e| e.kind == "node.retrying"), "{evs:?}");
    assert!(exec.state.failed);
}

/// R3: a pool whose roster has no runnable worker (every id unknown or disabled) is a config
/// error — the node fails on its first attempt, with no `node.retrying` event and no second
/// dispatch charged, and no runner call is made.
#[test]
fn pool_with_no_runnable_worker_fails_once_without_retry() {
    let dir = temp_dir("no-runnable");
    let store = Store::new(&dir);
    let b1 = create_bot(&store, bot_draft("甲", BotRole::Worker), 1_000).unwrap();
    let project = create_project(&store, project_draft(vec![b1.id.clone()]), 2_000).unwrap();

    // (a) every id unknown
    set_graph(
        &store,
        &project.id,
        pool_graph(
            &["ghost-1".to_string(), "ghost-2".to_string()],
            NodeKind::MergeConcat,
            json!({}),
            "写一份 README",
        ),
    );
    let runner = PoolRunner::new(vec![], &reply("不该被调用"));
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(3_000, &runner).unwrap();
    assert!(runner.calls().is_empty(), "{:?}", runner.calls());
    assert_eq!(exec.state.runs["pool"].state, NodeState::Failed);
    assert_eq!(exec.state.runs["pool"].attempt, 1, "no retry attempt was started");
    let err = exec.state.runs["pool"].error.clone().unwrap();
    assert!(err.contains("no runnable worker"), "{err}");
    assert_eq!(exec.state.dispatches, 2, "in + pool only; the retry was not charged");
    let evs = store.read_events(&project.id).unwrap();
    assert!(
        !evs.iter().any(|e| e.kind == "node.retrying"),
        "a config error must not emit node.retrying: {evs:?}"
    );
    assert!(evs.iter().any(|e| e.kind == "node.failed" && e.text.as_deref() == Some(err.as_str())));
    assert!(exec.state.failed);

    // (b) the only bot exists but is disabled -> same config failure, still no retry
    set_graph(
        &store,
        &project.id,
        pool_graph(&[b1.id.clone()], NodeKind::MergeConcat, json!({}), "再写一份 README"),
    );
    update_bot(
        &store,
        &b1.id,
        BotPatch { enabled: Some(false), ..Default::default() },
        3_500,
    )
    .unwrap();
    let runner = PoolRunner::new(vec![], &reply("不该被调用"));
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(4_000, &runner).unwrap();
    assert!(runner.calls().is_empty(), "{:?}", runner.calls());
    assert_eq!(exec.state.runs["pool"].state, NodeState::Failed);
    assert_eq!(exec.state.runs["pool"].attempt, 1);
    assert!(exec.state.runs["pool"]
        .error
        .as_deref()
        .unwrap()
        .contains("no runnable worker"));
    assert_eq!(exec.state.dispatches, 2);
    assert!(exec.state.failed);
}

/// R3 (coverage): all three merge nodes report `no usable candidates` as a deterministic config
/// error — one attempt, no `node.retrying`, no retry dispatch. The candidates port is fed a
/// single `status=failed` candidate through a transform so nothing usable survives.
#[test]
fn merge_nodes_fail_once_without_retry_when_no_usable_candidates() {
    let dir = temp_dir("merge-no-usable");
    let store = Store::new(&dir);
    let b1 = create_bot(&store, bot_draft("甲", BotRole::Worker), 1_000).unwrap();
    let project = create_project(&store, project_draft(vec![b1.id.clone()]), 2_000).unwrap();
    let runner = PoolRunner::new(vec![], "unused");
    for (i, (kind, config, label)) in [
        (NodeKind::MergeConcat, json!({}), "merge_concat"),
        (NodeKind::MergeVote, json!({}), "merge_vote"),
        (NodeKind::MergeJudge, json!({ "criteria": "性能" }), "merge_judge"),
    ]
    .iter()
    .enumerate()
    {
        set_graph(
            &store,
            &project.id,
            Graph {
                nodes: vec![
                    node("in", NodeKind::InputText, json!({ "text": format!("任务-{label}") })),
                    node(
                        "x",
                        NodeKind::Transform,
                        json!({ "template": "[{\"botId\":\"b\",\"status\":\"failed\",\"text\":\"nope\"}]" }),
                    ),
                    node("merge", *kind, config.clone()),
                ],
                edges: vec![
                    edge(("in", "out"), ("x", "in")),
                    edge(("x", "out"), ("merge", "candidates")),
                ],
            },
        );
        let mut exec = Executor::new(
            store.clone(),
            load_project(&store, &project.id).unwrap(),
            list_bots(&store).unwrap(),
        );
        exec.start(3_000 + i as i64, &runner).unwrap();
        assert_eq!(exec.state.runs["merge"].state, NodeState::Failed, "{label}");
        assert_eq!(exec.state.runs["merge"].attempt, 1, "{label}: no retry attempt was started");
        let err = exec.state.runs["merge"].error.clone().unwrap();
        assert!(err.contains(&format!("{label}: no usable candidates (1 received")), "{err}");
        assert_eq!(exec.state.dispatches, 3, "{label}: in + transform + merge only");
        let evs = store.read_events(&project.id).unwrap();
        assert!(
            !evs.iter().any(|e| e.kind == "node.retrying"),
            "{label}: a config error must not emit node.retrying: {evs:?}"
        );
        assert!(exec.state.failed, "{label}");
    }
}

/// R3 (coverage): a `bot_chat` node with a missing or unknown `botId` is a config error — one
/// attempt, no retry dispatch, runner never called.
#[test]
fn bot_chat_missing_or_unknown_bot_fails_once_without_retry() {
    let dir = temp_dir("bot-chat-config");
    let store = Store::new(&dir);
    let b1 = create_bot(&store, bot_draft("甲", BotRole::Worker), 1_000).unwrap();
    let project = create_project(&store, project_draft(vec![b1.id.clone()]), 2_000).unwrap();
    let runner = PoolRunner::new(vec![], &reply("不该被调用"));
    for (i, (config, needle)) in [
        (json!({}), "config.botId is required"),
        (json!({ "botId": "ghost" }), "unknown bot ghost"),
    ]
    .iter()
    .enumerate()
    {
        set_graph(
            &store,
            &project.id,
            Graph {
                nodes: vec![
                    node("in", NodeKind::InputText, json!({ "text": "你好" })),
                    node("bot", NodeKind::BotChat, config.clone()),
                ],
                edges: vec![edge(("in", "out"), ("bot", "task"))],
            },
        );
        let mut exec = Executor::new(
            store.clone(),
            load_project(&store, &project.id).unwrap(),
            list_bots(&store).unwrap(),
        );
        exec.start(3_000 + i as i64, &runner).unwrap();
        assert_eq!(exec.state.runs["bot"].state, NodeState::Failed, "{needle}");
        assert_eq!(exec.state.runs["bot"].attempt, 1, "{needle}: no retry attempt was started");
        let err = exec.state.runs["bot"].error.clone().unwrap();
        assert!(err.contains(needle), "{err}");
        assert_eq!(exec.state.dispatches, 2, "{needle}: in + bot only");
        let evs = store.read_events(&project.id).unwrap();
        assert!(!evs.iter().any(|e| e.kind == "node.retrying"), "{needle}: {evs:?}");
        assert!(runner.calls().is_empty(), "{needle}: the runner must not be called");
        assert!(exec.state.failed, "{needle}");
    }
}

/// `output_file` I/O stays retryable: attempt 1's artifact rename is blocked by a directory in
/// its place, the reducer retries (`node.retrying`) and attempt 2 writes `out-2.md`.
#[test]
fn output_file_io_failure_is_retryable() {
    let dir = temp_dir("output-io");
    let store = Store::new(&dir);
    let b1 = create_bot(&store, bot_draft("甲", BotRole::Worker), 1_000).unwrap();
    let project = create_project(&store, project_draft(vec![b1.id.clone()]), 2_000).unwrap();
    set_graph(
        &store,
        &project.id,
        Graph {
            nodes: vec![
                node("in", NodeKind::InputText, json!({ "text": "正文内容" })),
                node("out", NodeKind::OutputFile, json!({})),
            ],
            edges: vec![edge(("in", "out"), ("out", "content"))],
        },
    );
    // block attempt 1: a directory where `artifacts/out-1.md` would be renamed into place
    let blocker = store.project_dir(&project.id).join("artifacts").join("out-1.md");
    std::fs::create_dir_all(&blocker).unwrap();
    let runner = PoolRunner::new(vec![], "unused");
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(3_000, &runner).unwrap();
    assert_eq!(
        exec.state.runs["out"].state,
        NodeState::Done,
        "{:?}",
        exec.state.runs["out"].error
    );
    assert_eq!(exec.state.runs["out"].attempt, 2, "the I/O failure was retried");
    assert_eq!(exec.state.dispatches, 3, "in + out attempt1 + out attempt2");
    let evs = store.read_events(&project.id).unwrap();
    assert!(evs.iter().any(|e| e.kind == "node.retrying"), "{evs:?}");
    assert_eq!(artifact_text(&store, &project.id, "out-2.md"), "正文内容");
    assert!(exec.state.completed);
}

/// R6: an event-write failure inside the `bot_pool` worker loop aborts the pool with a retryable
/// `NodeFail` -> the reducer retries the whole pool, and the retry re-charges `Fanout` (R8).
/// Write #6 is the first worker's `node.pool_worker` append (the one-shot fault seam).
#[test]
fn pool_mid_loop_event_failure_retries_the_pool_and_recharges_fanout() {
    let dir = temp_dir("pool-event-fail");
    let store = Store::new(&dir);
    let b1 = create_bot(&store, bot_draft("甲", BotRole::Worker), 1_000).unwrap();
    let b2 = create_bot(&store, bot_draft("乙", BotRole::Worker), 1_001).unwrap();
    let ids = vec![b1.id.clone(), b2.id.clone()];
    let project = create_project(&store, project_draft(ids.clone()), 2_000).unwrap();
    set_graph(
        &store,
        &project.id,
        pool_graph(&ids, NodeKind::MergeConcat, json!({}), "写一份 README"),
    );
    let runner = PoolRunner::new(
        vec![(&b1.id, Ok(&reply("甲"))), (&b2.id, Ok(&reply("乙")))],
        "unused",
    );
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    // appends before the fault: project.started(1), node.dispatched in(2), node.completed in(3),
    // node.dispatched pool(4), node.artifact pool-<b1>-1(5), node.pool_worker b1(6) <- fails
    exec.fail_event_write_at(6);
    exec.start(3_000, &runner).unwrap();
    assert!(exec.state.completed, "{:?}", exec.state.runs["pool"]);
    assert_eq!(exec.state.runs["pool"].state, NodeState::Done);
    assert_eq!(exec.state.runs["pool"].attempt, 2, "the pool was retried as a whole");
    assert_eq!(
        runner.bot_ids(),
        vec![b1.id.clone(), b1.id.clone(), b2.id.clone()],
        "attempt 1 died after the first worker; attempt 2 re-dispatched both"
    );
    // in(1) + attempt1(pool 1 + extra 1) + attempt2(pool 1 + extra 1) + merge(1) + out(1) = 7
    assert_eq!(exec.state.dispatches, 7, "the retry re-charged Fanout");
    let evs = store.read_events(&project.id).unwrap();
    let retry = evs
        .iter()
        .find(|e| e.kind == "node.retrying")
        .expect("node.retrying");
    assert_eq!(retry.text.as_deref(), Some("injected event write failure"), "{retry:?}");
    assert_eq!(
        evs.iter().filter(|e| e.kind == "node.pool_worker").count(),
        2,
        "attempt 2 logged both workers"
    );
}

/// R5b (overrun): raising the budget while the project is paused over its cap keeps the cap at
/// least at `dispatches` — an overrun (dispatches 5, cap 3) raised to 4 gives cap 5, not 4.
#[test]
fn raising_the_budget_over_an_overrun_keeps_the_cap_above_dispatches() {
    let dir = temp_dir("budget-overrun");
    let store = Store::new(&dir);
    let mut ids = Vec::new();
    for (i, name) in ["甲", "乙", "丙", "丁"].iter().enumerate() {
        ids.push(create_bot(&store, bot_draft(name, BotRole::Worker), 1_000 + i as i64).unwrap().id);
    }
    let project = create_project(&store, project_draft(vec![ids[0].clone()]), 2_000).unwrap();
    set_graph(&store, &project.id, pool_graph(&ids, NodeKind::MergeConcat, json!({}), "写一份 README"));
    update_project(
        &store,
        &project.id,
        ProjectPatch { max_dispatches: Some(3), ..Default::default() },
        2_100,
    )
    .unwrap();
    let runner = PoolRunner::new(vec![], &reply("同一份"));
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(3_000, &runner).unwrap();
    assert!(exec.state.paused);
    assert_eq!(exec.state.dispatches, 5, "in(1) + pool(1) + 3 extra workers");
    assert_eq!(exec.state.max_dispatches, 3, "the fan-out overran the cap of 3");

    // raise 3 -> 4 without resuming: the cap must not drop below what was already dispatched
    update_project(
        &store,
        &project.id,
        ProjectPatch { max_dispatches: Some(4), ..Default::default() },
        3_500,
    )
    .unwrap();
    let mut exec2 = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    assert_eq!(exec2.state.budget_window, 4, "the new window size is adopted");
    assert_eq!(exec2.state.max_dispatches, 5, "raising the budget keeps the cap >= dispatches");
    assert!(exec2.state.paused, "still paused: 5 dispatches are already spent");
    exec2.resume(4_000, &runner).unwrap();
    assert_eq!(exec2.state.max_dispatches, 9, "dispatches(5) + window(4)");
    assert!(exec2.state.completed);
    assert_eq!(exec2.state.dispatches, 7, "in + pool + 3 extra + merge + out");
}

// ---------------------------------------------------------------------------
// merge_vote: normalised tally
// ---------------------------------------------------------------------------

/// `merge_vote` used to bucket on `text.trim()` alone, so "方案X" and "方案X！" were two different
/// votes. The tally key is now normalised (full-width folded, lowercased, whitespace collapsed,
/// punctuation dropped) while the reported winner / tally text keeps the first-seen spelling.
#[test]
fn merge_vote_normalises_case_width_whitespace_and_punctuation() {
    let dir = temp_dir("vote-normalize");
    let store = Store::new(&dir);
    let b1 = create_bot(&store, bot_draft("甲", BotRole::Worker), 1_000).unwrap();
    let b2 = create_bot(&store, bot_draft("乙", BotRole::Worker), 1_001).unwrap();
    let b3 = create_bot(&store, bot_draft("丙", BotRole::Worker), 1_002).unwrap();
    let b4 = create_bot(&store, bot_draft("丁", BotRole::Worker), 1_003).unwrap();
    let ids = vec![b1.id.clone(), b2.id.clone(), b3.id.clone(), b4.id.clone()];
    let project = create_project(&store, project_draft(vec![b1.id.clone()]), 2_000).unwrap();
    set_graph(
        &store,
        &project.id,
        pool_graph(&ids, NodeKind::MergeVote, json!({}), "投票：归一化计数"),
    );
    let runner = PoolRunner::new(
        vec![
            (&b1.id, Ok(&reply("用 Rust 写"))),
            (&b2.id, Ok(&reply("  用  RUST 写！ "))),
            (&b3.id, Ok(&reply("用 Rust 写。"))),
            (&b4.id, Ok(&reply("用 Go 写"))),
        ],
        "unused",
    );
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(3_000, &runner).unwrap();
    assert!(exec.state.completed, "{:?}", exec.state.runs["merge"]);
    let voted = exec.state.runs["merge"].output.as_ref().unwrap()["out"].clone();
    assert_eq!(voted["winner"], "用 Rust 写", "first-seen spelling: {voted}");
    assert_eq!(voted["count"], 3, "{voted}");
    assert_eq!(voted["total"], 4, "{voted}");
    let tally = voted["tally"].as_array().unwrap();
    assert_eq!(tally.len(), 2, "{voted}");
    assert_eq!(tally[0]["text"], "用 Rust 写");
    assert_eq!(tally[0]["key"], "用 rust 写");
    assert_eq!(tally[0]["count"], 3);
    assert_eq!(tally[1]["key"], "用 go 写");
    assert_eq!(tally[1]["count"], 1);
}

// ---------------------------------------------------------------------------
// cancel: cooperative stop through `cancel.flag`
// ---------------------------------------------------------------------------

/// Drops the project's cancel flag during its first dispatch — the user hitting 取消 while a
/// `bot_pool` is mid-flight (each worker is a multi-minute webview turn).
struct CancelOnFirstRunner {
    store: Store,
    project_id: String,
    calls: RefCell<Vec<String>>,
}

impl CancelOnFirstRunner {
    fn new(store: &Store, project_id: &str) -> Self {
        Self {
            store: store.clone(),
            project_id: project_id.to_string(),
            calls: RefCell::new(Vec::new()),
        }
    }
}

impl NodeRunner for CancelOnFirstRunner {
    fn run(&self, req: &NodeRequest) -> Result<NodeOutput, String> {
        self.calls.borrow_mut().push(req.bot_id.clone().unwrap_or_default());
        if self.calls.borrow().len() == 1 {
            self.store.request_cancel(&self.project_id).unwrap();
        }
        Ok(NodeOutput::reply(reply("甲的方案")))
    }
}

#[test]
fn cancel_flag_stops_a_pool_between_workers() {
    let dir = temp_dir("cancel-pool");
    let store = Store::new(&dir);
    let b1 = create_bot(&store, bot_draft("甲", BotRole::Worker), 1_000).unwrap();
    let b2 = create_bot(&store, bot_draft("乙", BotRole::Worker), 1_001).unwrap();
    let b3 = create_bot(&store, bot_draft("丙", BotRole::Worker), 1_002).unwrap();
    let ids = vec![b1.id.clone(), b2.id.clone(), b3.id.clone()];
    let project = create_project(&store, project_draft(vec![b1.id.clone()]), 2_000).unwrap();
    set_graph(
        &store,
        &project.id,
        pool_graph(&ids, NodeKind::MergeVote, json!({}), "取消测试：写一份 README"),
    );

    let runner = CancelOnFirstRunner::new(&store, &project.id);
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(3_000, &runner).unwrap();

    // the flag was seen before worker #2: only the first bot was dispatched
    assert_eq!(runner.calls.borrow().clone(), vec![b1.id.clone()]);
    assert!(exec.state.cancelled);
    assert_eq!(exec.state.runs["in"].state, NodeState::Done, "finished work stays Done");
    assert_eq!(exec.state.runs["pool"].state, NodeState::Cancelled);
    assert_eq!(exec.state.runs["merge"].state, NodeState::Cancelled);
    assert_eq!(exec.state.runs["out"].state, NodeState::Cancelled);
    // in(1) + pool(1) + the 2 extra workers charged up-front by Fanout
    assert_eq!(exec.state.dispatches, 4);
    assert_eq!(exec.project.status, ProjectStatus::Cancelled);
    assert_eq!(load_project(&store, &project.id).unwrap().status, ProjectStatus::Cancelled);
    assert!(!store.cancel_requested(&project.id), "the flag is consumed");
    let events_path = store.project_dir(&project.id).join("events.jsonl");
    let events = std::fs::read_to_string(&events_path).unwrap();
    assert!(events.contains("project.cancelled"), "{events}");
    assert_eq!(
        events.matches("\"node.pool_worker\"").count(),
        1,
        "only one worker ran: {events}"
    );

    // terminal: resume / start / pause are no-ops and record nothing
    exec.resume(4_000, &runner).unwrap();
    exec.start(5_000, &runner).unwrap();
    exec.pause(6_000, &runner).unwrap();
    assert_eq!(runner.calls.borrow().len(), 1);
    assert!(exec.state.cancelled && !exec.state.paused && !exec.state.completed);
    assert_eq!(exec.project.status, ProjectStatus::Cancelled);
    assert_eq!(
        std::fs::read_to_string(&events_path).unwrap(),
        events,
        "a cancelled project records no further events"
    );
}

#[test]
fn cancel_flag_before_start_dispatches_nothing() {
    let dir = temp_dir("cancel-pre");
    let store = Store::new(&dir);
    let b1 = create_bot(&store, bot_draft("甲", BotRole::Worker), 1_000).unwrap();
    let b2 = create_bot(&store, bot_draft("乙", BotRole::Worker), 1_001).unwrap();
    let ids = vec![b1.id.clone(), b2.id.clone()];
    let project = create_project(&store, project_draft(vec![b1.id.clone()]), 2_000).unwrap();
    set_graph(
        &store,
        &project.id,
        pool_graph(&ids, NodeKind::MergeVote, json!({}), "取消测试：还没开始就取消"),
    );
    store.request_cancel(&project.id).unwrap();

    let runner = PoolRunner::new(vec![], "unused");
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(3_000, &runner).unwrap();

    assert!(runner.calls().is_empty(), "no worker was dispatched: {:?}", runner.calls());
    assert!(exec.state.cancelled);
    assert_eq!(exec.state.runs["in"].state, NodeState::Cancelled);
    assert_eq!(exec.state.runs["pool"].state, NodeState::Cancelled);
    assert_eq!(exec.state.runs["merge"].state, NodeState::Cancelled);
    assert_eq!(exec.state.runs["out"].state, NodeState::Cancelled);
    assert_eq!(exec.project.status, ProjectStatus::Cancelled);
    assert!(!store.cancel_requested(&project.id), "the flag is consumed");
}

/// A cancel request that lands while the *last* node runs (no checkpoint left before the queue
/// drains) must not survive as a stale `cancel.flag`: the run finished, so the next advance of
/// this project (after a graph edit) would otherwise be cancelled before dispatching anything.
#[test]
fn cancel_flag_during_the_last_node_is_dropped_when_the_project_completes() {
    let dir = temp_dir("cancel-stale");
    let store = Store::new(&dir);
    let b1 = create_bot(&store, bot_draft("甲", BotRole::Worker), 1_000).unwrap();
    let project = create_project(&store, project_draft(vec![b1.id.clone()]), 2_000).unwrap();
    set_graph(
        &store,
        &project.id,
        Graph {
            nodes: vec![
                node("in", NodeKind::InputText, json!({ "text": "写一份 README" })),
                node("bot", NodeKind::BotChat, json!({ "botId": b1.id })),
            ],
            edges: vec![edge(("in", "out"), ("bot", "task"))],
        },
    );

    let runner = CancelOnFirstRunner::new(&store, &project.id);
    let mut exec = Executor::new(
        store.clone(),
        load_project(&store, &project.id).unwrap(),
        list_bots(&store).unwrap(),
    );
    exec.start(3_000, &runner).unwrap();

    assert_eq!(runner.calls.borrow().clone(), vec![b1.id.clone()]);
    assert!(exec.state.completed, "the last node finished: {:?}", exec.state.runs["bot"]);
    assert!(!exec.state.cancelled);
    assert_eq!(exec.project.status, ProjectStatus::Completed);
    assert!(
        !store.cancel_requested(&project.id),
        "a stale cancel.flag would cancel the next run of this project"
    );
}
