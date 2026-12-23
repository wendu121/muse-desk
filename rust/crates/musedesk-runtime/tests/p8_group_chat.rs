//! P8.35: the `group_chat` node — a round-table of bots on one task, modelled on OpenMausBot.
//!
//! Contract pinned here:
//! - members run in a ring; when a `reviewerBotId` is set the round ends at the reviewer (a
//!   reviewer outside `botIds` speaks last, after every member);
//! - the reviewer's `VERDICT: PASS` ends the group with `verdict = "pass"`; `VERDICT: REWORK |
//!   <reason>` bumps `rounds` and restarts the ring from `reworkFrom` (default: first member);
//!   more than `maxReworks` rework rounds (hard ceiling 4) ends with `rounds_exhausted`;
//!   a review without a usable VERDICT line fails open to `pass` + a warning;
//! - `maxTurns` (default 12, hard ceiling 24) caps the real dispatches; every turn after the
//!   first is charged as a `Fanout` extra before it runs, so `dispatches == turns`;
//! - responder routing: `@mention` > lead `NEXT:` line > `auto` decider bot (numbered choice,
//!   `N+1` = keep the order, unusable reply = fail open to round-robin);
//! - `DELEGATE: <bot> | <task>` runs the target on a fresh thread (no group transcript in its
//!   prompt), honours `delegateBotIds` as a whitelist, and a rejected delegation is a warning;
//! - unknown / disabled members are reported in `skipped` instead of failing the node; an empty
//!   or errored turn is recorded as a failed transcript entry and the group keeps going; all
//!   turns failed = retryable; a cancel flag stops the group between turns;
//! - a degraded run (`failed > 0`) is never cached.

use musedesk_core::catalog::node_catalog;
use musedesk_core::domain::{BotRole, Bot, Edge, Graph, Node, NodeKind, PortRef, Project};
use musedesk_core::graph::NodeState;
use musedesk_core::store::Store;
use musedesk_runtime::bots::*;
use musedesk_runtime::executor::*;
use musedesk_runtime::projects::*;
use serde_json::json;
use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("musedesk-p8-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// One scripted answer: text (may be empty) or a runner error.
enum Reply {
    Text(String),
    Err(String),
}

/// Replies are queued per bot id and consumed in call order (an exhausted queue answers `ok`);
/// every call records `(node, bot, prompt)`.
struct SeqRunner {
    calls: RefCell<Vec<(String, String, String)>>,
    queues: RefCell<BTreeMap<String, VecDeque<Reply>>>,
    /// Reply used for every call once the queue is empty (instead of the `ok` default).
    sticky: RefCell<BTreeMap<String, String>>,
}

impl SeqRunner {
    fn new() -> Self {
        Self {
            calls: RefCell::new(Vec::new()),
            queues: RefCell::new(BTreeMap::new()),
            sticky: RefCell::new(BTreeMap::new()),
        }
    }

    /// Answer every call of `bot` with `text` once its queue is drained.
    fn always(self, bot: &Bot, text: &str) -> Self {
        self.sticky.borrow_mut().insert(bot.id.clone(), text.to_string());
        self
    }

    fn say(self, bot: &Bot, reply: Reply) -> Self {
        self.queues
            .borrow_mut()
            .entry(bot.id.clone())
            .or_default()
            .push_back(reply);
        self
    }

    fn text(self, bot: &Bot, text: &str) -> Self {
        self.say(bot, Reply::Text(text.to_string()))
    }

    fn fail(self, bot: &Bot, msg: &str) -> Self {
        self.say(bot, Reply::Err(msg.to_string()))
    }

    /// Bot ids in call order (node-scoped: `g` only).
    fn bot_order(&self) -> Vec<String> {
        self.calls
            .borrow()
            .iter()
            .filter(|(n, _, _)| n == "g")
            .map(|(_, b, _)| b.clone())
            .collect()
    }

    fn calls_for(&self, bot: &str) -> Vec<String> {
        self.calls
            .borrow()
            .iter()
            .filter(|(_, b, _)| b == bot)
            .map(|(_, _, p)| p.clone())
            .collect()
    }

    fn total(&self) -> usize {
        self.calls.borrow().len()
    }

    fn calls_on(&self, node: &str) -> usize {
        self.calls.borrow().iter().filter(|(n, _, _)| n == node).count()
    }
}

impl NodeRunner for SeqRunner {
    fn run(&self, req: &NodeRequest) -> Result<NodeOutput, String> {
        let bot = req.bot_id.clone().unwrap_or_default();
        self.calls
            .borrow_mut()
            .push((req.node_id.clone(), bot.clone(), req.prompt.clone().unwrap_or_default()));
        let next = self
            .queues
            .borrow_mut()
            .get_mut(&bot)
            .and_then(|q| q.pop_front());
        match next {
            Some(Reply::Text(t)) => Ok(NodeOutput::reply(t)),
            Some(Reply::Err(e)) => Err(e),
            None => match self.sticky.borrow().get(&bot) {
                Some(t) => Ok(NodeOutput::reply(t.clone())),
                None => Ok(NodeOutput::reply("ok")),
            },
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
        name: "P8 群聊".into(),
        brief: "写 README".into(),
        goal: String::new(),
        member_bot_ids: vec![member.to_string()],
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

fn set_graph(store: &Store, project_id: &str, graph: Graph) {
    update_project(
        store,
        project_id,
        ProjectPatch { graph: Some(graph), ..Default::default() },
        1_500,
    )
    .unwrap();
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

fn events_of(store: &Store, project_id: &str, kind: &str) -> Vec<String> {
    store
        .read_events(project_id)
        .unwrap()
        .iter()
        .filter(|e| e.kind == kind)
        .map(|e| e.text.clone().unwrap_or_default())
        .collect()
}

/// `(store, project, bots)` — the bots are created in `names` order; the project is a scratch
/// project whose default single-bot graph is replaced by `set_graph`.
fn setup(tag: &str, names: &[&str]) -> (Store, Project, Vec<Bot>) {
    let dir = temp_dir(tag);
    let store = Store::new(&dir);
    let mut bots = Vec::new();
    for (i, name) in names.iter().enumerate() {
        bots.push(create_bot(&store, bot_draft(name), 1_000 + i as i64).unwrap());
    }
    let placeholder = create_bot(&store, bot_draft("占位成员"), 900).unwrap();
    let project = create_project(&store, project_draft(&placeholder.id), 2_000).unwrap();
    (store, project, bots)
}

fn artifacts(store: &Store, project_id: &str) -> Vec<String> {
    let dir = store.project_dir(project_id).join("artifacts");
    let mut out: Vec<String> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().to_string())
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

fn group_graph(config: serde_json::Value) -> Graph {
    Graph {
        nodes: vec![node("g", NodeKind::GroupChat, config)],
        edges: vec![],
    }
}

/// Runs one single-node `group_chat` graph and returns the executor.
fn run_group(store: &Store, project: &Project, config: serde_json::Value, runner: &SeqRunner) -> Executor {
    set_graph(store, &project.id, group_graph(config));
    let mut exec = exec_for(store, &project.id);
    exec.start(3_000, runner).unwrap();
    exec
}

// ---------------------------------------------------------------------------
// round-robin + reviewer gate
// ---------------------------------------------------------------------------

#[test]
fn group_chat_round_robin_runs_members_then_reviewer_and_passes() {
    let (store, project, b) = setup("rr-pass", &["策划", "写码", "验收"]);
    let (a, w, c) = (&b[0], &b[1], &b[2]);
    let runner = SeqRunner::new()
        .text(a, "方案：先写大纲")
        .text(w, "代码：fn main() {}")
        .text(c, "逐条检查：无改动事实 / 无新增细节 / 无漏指令 / 无回归\nVERDICT: PASS");

    let exec = run_group(
        &store,
        &project,
        json!({ "botIds": [a.id, w.id, c.id], "reviewerBotId": c.id }),
        &runner,
    );

    let out = exec.state.runs["g"].output.clone().unwrap();
    assert_eq!(out["verdict"], "pass", "{out}");
    assert_eq!(out["turns"].as_u64(), Some(3), "{out}");
    assert_eq!(out["rounds"].as_u64(), Some(1));
    assert_eq!(out["reworks"].as_u64(), Some(0));
    assert_eq!(out["ok"].as_u64(), Some(3));
    assert_eq!(out["failed"].as_u64(), Some(0));
    assert!(out["warnings"].as_array().unwrap().is_empty(), "{out}");
    assert!(out["skipped"].as_array().unwrap().is_empty(), "{out}");
    assert!(out["delegations"].as_array().unwrap().is_empty(), "{out}");

    // the ring: member, member, reviewer — the reviewer is a member so the round ends at it
    assert_eq!(runner.bot_order(), vec![a.id.clone(), w.id.clone(), c.id.clone()]);
    // one node dispatch + one Fanout extra per turn after the first
    assert_eq!(exec.state.dispatches, 3, "dispatches == turns");
    assert_eq!(exec.state.runs["g"].state, NodeState::Done);

    // transcript: kinds + verdict on the reviewer entry
    let tr = out["transcript"].as_array().unwrap();
    assert_eq!(tr.len(), 3);
    assert_eq!(tr[0]["kind"], "work");
    assert_eq!(tr[0]["name"], "策划");
    assert_eq!(tr[0]["role"], "worker");
    assert_eq!(tr[0]["text"], "方案：先写大纲");
    assert_eq!(tr[1]["kind"], "work");
    assert_eq!(tr[2]["kind"], "review");
    assert_eq!(tr[2]["verdict"], "pass");
    assert_eq!(tr[2]["status"], "done");

    // `out` renders the transcript; the reviewer line carries the verdict marker
    let text = out["out"].as_str().unwrap();
    assert!(
        text.starts_with("## 第1轮 · 策划（worker）\n方案：先写大纲"),
        "{text}"
    );
    assert!(
        text.contains("## 第1轮 · 验收（worker） · 审核 · VERDICT: pass"),
        "{text}"
    );

    // the reviewer prompt asks for the VERDICT line, members get the routing instructions
    let c_prompt = &runner.calls_for(&c.id)[0];
    assert!(c_prompt.contains("VERDICT: REWORK | <具体修改点>"), "{c_prompt}");
    assert!(c_prompt.contains("逐条检查"), "{c_prompt}");
    let a_prompt = &runner.calls_for(&a.id)[0];
    assert!(a_prompt.contains("只输出你这一棒的产出"), "{a_prompt}");
    assert!(a_prompt.contains("DELEGATE: <Bot 名或 ID> | <任务>"), "{a_prompt}");
    assert!(a_prompt.contains("第 1 轮"), "{a_prompt}");

    // every turn wrote its tagged artifact
    assert_eq!(
        artifacts(&store, &project.id),
        vec![
            format!("g-r1-t1-{}-1.md", a.id),
            format!("g-r1-t2-{}-1.md", w.id),
            format!("g-r1-t3-{}-1.md", c.id),
        ]
    );
    let t2 = std::fs::read_to_string(
        store.project_dir(&project.id).join("artifacts").join(format!("g-r1-t2-{}-1.md", w.id)),
    )
    .unwrap();
    assert!(t2.contains("fn main"), "{t2}");
}

#[test]
fn group_chat_prompt_carries_the_task_and_the_previous_turns() {
    let (store, project, b) = setup("task-ctx", &["策划", "写码"]);
    let (a, w) = (&b[0], &b[1]);
    let runner = SeqRunner::new()
        .text(a, "第一步：列大纲")
        .text(w, "第二步：补细节");
    set_graph(
        &store,
        &project.id,
        Graph {
            nodes: vec![
                node("t", NodeKind::InputText, json!({ "text": "写一个 README，含安装与用法" })),
                node("g", NodeKind::GroupChat, json!({ "botIds": [a.id, w.id] })),
            ],
            edges: vec![edge(("t", "out"), ("g", "task"))],
        },
    );
    let mut exec = exec_for(&store, &project.id);
    exec.start(3_000, &runner).unwrap();
    let out = exec.state.runs["g"].output.clone().unwrap();
    assert_eq!(out["verdict"], "no_reviewer", "{out}");
    assert_eq!(out["turns"].as_u64(), Some(2));
    // 1 dispatch for the InputText node + 2 turns
    assert_eq!(exec.state.dispatches, 3);

    let a_prompt = &runner.calls_for(&a.id)[0];
    assert!(a_prompt.contains("写一个 README，含安装与用法"), "{a_prompt}");
    // turn 2 sees turn 1 in its context slot
    let w_prompt = &runner.calls_for(&w.id)[0];
    assert!(w_prompt.contains("## 群聊记录"), "{w_prompt}");
    assert!(w_prompt.contains("第一步：列大纲"), "{w_prompt}");
    assert!(w_prompt.contains("## 第1轮 · 策划（worker）"), "{w_prompt}");
    // turn 1 has no transcript yet
    assert!(!a_prompt.contains("## 群聊记录"), "{a_prompt}");
}

#[test]
fn group_chat_rework_restarts_from_rework_from_then_passes() {
    let (store, project, b) = setup("rework", &["策划", "写码", "验收"]);
    let (a, w, c) = (&b[0], &b[1], &b[2]);
    let runner = SeqRunner::new()
        .text(a, "方案 v1：先写大纲")
        .text(w, "代码 v1")
        .text(c, "缺少验收标准\nVERDICT: REWORK | 方案缺少验收标准")
        .text(a, "方案 v2：补上验收标准")
        .text(w, "代码 v2")
        .text(c, "VERDICT: PASS");

    let exec = run_group(
        &store,
        &project,
        json!({ "botIds": [a.id, w.id, c.id], "reviewerBotId": c.id, "maxReworks": 3 }),
        &runner,
    );

    let out = exec.state.runs["g"].output.clone().unwrap();
    assert_eq!(out["verdict"], "pass", "{out}");
    assert_eq!(out["turns"].as_u64(), Some(6), "{out}");
    assert_eq!(out["rounds"].as_u64(), Some(2), "{out}");
    assert_eq!(out["reworks"].as_u64(), Some(1), "{out}");
    assert_eq!(out["ok"].as_u64(), Some(6));
    assert_eq!(out["failed"].as_u64(), Some(0));
    assert!(out["warnings"].as_array().unwrap().is_empty(), "{out}");
    assert_eq!(
        runner.bot_order(),
        vec![
            a.id.clone(),
            w.id.clone(),
            c.id.clone(),
            a.id.clone(),
            w.id.clone(),
            c.id.clone()
        ]
    );
    assert_eq!(exec.state.dispatches, 6, "dispatches == turns");

    let tr = out["transcript"].as_array().unwrap();
    assert_eq!(tr.len(), 6);
    assert_eq!(tr[2]["verdict"], "rework");
    assert_eq!(tr[2]["reason"], "方案缺少验收标准");
    assert_eq!(tr[2]["round"].as_u64(), Some(1));
    assert_eq!(tr[3]["round"].as_u64(), Some(2));
    assert_eq!(tr[5]["verdict"], "pass");

    // round 2 carries the rework note and the reviewer's words in the transcript context
    let a2 = &runner.calls_for(&a.id)[1];
    assert!(a2.contains("上一轮审核打了回来"), "{a2}");
    assert!(a2.contains("第 2 轮"), "{a2}");
    assert!(a2.contains("VERDICT: REWORK | 方案缺少验收标准"), "{a2}");
    assert!(a2.contains("## 第2轮") || a2.contains("## 第1轮"), "{a2}");

    // round-2 artifacts are tagged r2 (round 1's r1 files are kept)
    let files = artifacts(&store, &project.id);
    assert_eq!(files.len(), 6, "{files:?}");
    assert!(files.contains(&format!("g-r2-t4-{}-1.md", a.id)), "{files:?}");
    assert!(files.contains(&format!("g-r2-t6-{}-1.md", c.id)), "{files:?}");
}

#[test]
fn group_chat_rework_from_a_later_member_rotates_the_round_start() {
    let (store, project, b) = setup("rework-from", &["策划", "写码", "验收"]);
    let (a, w, c) = (&b[0], &b[1], &b[2]);
    let runner = SeqRunner::new()
        .text(a, "方案")
        .text(w, "代码 v1")
        .text(c, "VERDICT: REWORK | 代码少一个测试")
        .text(w, "代码 v2")
        .text(a, "方案 v2")
        .text(c, "VERDICT: PASS");

    let exec = run_group(
        &store,
        &project,
        json!({
            "botIds": [a.id, w.id, c.id],
            "reviewerBotId": c.id,
            "reworkFrom": w.id,
            "maxReworks": 3
        }),
        &runner,
    );
    let out = exec.state.runs["g"].output.clone().unwrap();
    assert_eq!(out["verdict"], "pass", "{out}");
    assert_eq!(out["turns"].as_u64(), Some(6), "{out}");
    assert_eq!(out["rounds"].as_u64(), Some(2));
    assert_eq!(out["reworks"].as_u64(), Some(1));
    // round 2 restarts at 写码 and still visits every member once (rev52: the reviewer moves to
    // the tail instead of cutting the ring short)
    assert_eq!(
        runner.bot_order(),
        vec![
            a.id.clone(),
            w.id.clone(),
            c.id.clone(),
            w.id.clone(),
            a.id.clone(),
            c.id.clone()
        ]
    );
    let tr = out["transcript"].as_array().unwrap();
    assert_eq!(tr[3]["botId"], w.id.as_str());
    assert_eq!(tr[4]["botId"], a.id.as_str());
    assert_eq!(tr[5]["kind"], "review");
    assert_eq!(runner.calls_for(&a.id).len(), 2);
}

#[test]
fn group_chat_rounds_exhausted_after_max_reworks() {
    let (store, project, b) = setup("exhausted", &["策划", "写码", "验收"]);
    let (a, w, c) = (&b[0], &b[1], &b[2]);
    let runner = SeqRunner::new()
        .text(c, "VERDICT: REWORK | 还是不行")
        .text(c, "VERDICT: REWORK | 仍然不行");

    let exec = run_group(
        &store,
        &project,
        json!({
            "botIds": [a.id, w.id, c.id],
            "reviewerBotId": c.id,
            "maxReworks": 1
        }),
        &runner,
    );
    let out = exec.state.runs["g"].output.clone().unwrap();
    assert_eq!(out["verdict"], "rounds_exhausted", "{out}");
    // round 1 (A, B, C) + round 2 (A, B, C) — the 2nd rework exceeds maxReworks=1
    assert_eq!(out["turns"].as_u64(), Some(6), "{out}");
    assert_eq!(out["rounds"].as_u64(), Some(2), "{out}");
    assert_eq!(out["reworks"].as_u64(), Some(2), "{out}");
    assert_eq!(out["ok"].as_u64(), Some(6));
    let warnings = out["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{out}");
    assert!(
        warnings[0].as_str().unwrap().contains("after 1 rework round(s)"),
        "{out}"
    );
    assert_eq!(exec.state.dispatches, 6);
    let tr = out["transcript"].as_array().unwrap();
    assert_eq!(tr.len(), 6);
    assert_eq!(tr[5]["verdict"], "rework");
}

#[test]
fn group_chat_max_reworks_is_clamped_to_four() {
    let (store, project, b) = setup("clamp", &["甲", "乙", "丙"]);
    let (a, w, c) = (&b[0], &b[1], &b[2]);
    // five rework reviews: the 5th one exceeds the hard ceiling of 4 rework rounds
    let runner = SeqRunner::new()
        .text(c, "VERDICT: REWORK | r1")
        .text(c, "VERDICT: REWORK | r2")
        .text(c, "VERDICT: REWORK | r3")
        .text(c, "VERDICT: REWORK | r4")
        .text(c, "VERDICT: REWORK | r5");

    let exec = run_group(
        &store,
        &project,
        json!({
            "botIds": [a.id, w.id, c.id],
            "reviewerBotId": c.id,
            "maxReworks": 99,
            "maxTurns": 24
        }),
        &runner,
    );
    let out = exec.state.runs["g"].output.clone().unwrap();
    assert_eq!(out["verdict"], "rounds_exhausted", "{out}");
    assert_eq!(out["turns"].as_u64(), Some(15), "5 rounds x 3 members, {out}");
    assert_eq!(out["rounds"].as_u64(), Some(5));
    assert_eq!(out["reworks"].as_u64(), Some(5));
    assert_eq!(exec.state.dispatches, 15);
    assert!(
        out["warnings"][0].as_str().unwrap().contains("after 4 rework round(s)"),
        "{out}"
    );
}

#[test]
fn group_chat_reviewer_without_verdict_fails_open() {
    let (store, project, b) = setup("no-verdict", &["策划", "写码", "验收"]);
    let (a, w, c) = (&b[0], &b[1], &b[2]);
    let runner = SeqRunner::new()
        .text(a, "方案")
        .text(w, "代码")
        .text(c, "整体看起来不错，可以发布。");

    let exec = run_group(
        &store,
        &project,
        json!({ "botIds": [a.id, w.id, c.id], "reviewerBotId": c.id }),
        &runner,
    );
    let out = exec.state.runs["g"].output.clone().unwrap();
    assert_eq!(out["verdict"], "pass", "{out}");
    assert_eq!(out["turns"].as_u64(), Some(3));
    assert_eq!(out["rounds"].as_u64(), Some(1));
    let warnings = out["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{out}");
    assert!(
        warnings[0]
            .as_str()
            .unwrap()
            .contains(&format!("reviewer {} gave no VERDICT line in round 1", c.id)),
        "{out}"
    );
    assert_eq!(out["transcript"][2]["verdict"], "pass");
}

#[test]
fn group_chat_unknown_verdict_word_fails_open() {
    let (store, project, b) = setup("bad-verdict", &["策划", "验收"]);
    let (a, c) = (&b[0], &b[1]);
    let runner = SeqRunner::new()
        .text(a, "方案")
        .text(c, "VERDICT: MAYBE\n大概还行");

    let exec = run_group(
        &store,
        &project,
        json!({ "botIds": [a.id, c.id], "reviewerBotId": c.id }),
        &runner,
    );
    let out = exec.state.runs["g"].output.clone().unwrap();
    assert_eq!(out["verdict"], "pass", "{out}");
    assert_eq!(out["turns"].as_u64(), Some(2));
    assert!(out["warnings"][0].as_str().unwrap().contains("gave no VERDICT line"));
}

#[test]
fn group_chat_without_reviewer_reports_no_reviewer() {
    let (store, project, b) = setup("no-reviewer", &["策划", "写码"]);
    let (a, w) = (&b[0], &b[1]);
    let runner = SeqRunner::new().text(a, "方案").text(w, "代码");

    let exec = run_group(&store, &project, json!({ "botIds": [a.id, w.id] }), &runner);
    let out = exec.state.runs["g"].output.clone().unwrap();
    assert_eq!(out["verdict"], "no_reviewer", "{out}");
    assert_eq!(out["turns"].as_u64(), Some(2));
    assert_eq!(out["ok"].as_u64(), Some(2));
    assert!(out["warnings"].as_array().unwrap().is_empty(), "{out}");
    assert_eq!(out["transcript"].as_array().unwrap().len(), 2);
    assert_eq!(runner.bot_order(), vec![a.id.clone(), w.id.clone()]);
    assert_eq!(exec.state.dispatches, 2);
}

#[test]
fn group_chat_reviewer_outside_members_speaks_last() {
    let (store, project, b) = setup("outside-reviewer", &["策划", "写码", "验收"]);
    let (a, w, c) = (&b[0], &b[1], &b[2]);
    let runner = SeqRunner::new()
        .text(a, "方案")
        .text(w, "代码")
        .text(c, "VERDICT: PASS");

    let exec = run_group(
        &store,
        &project,
        json!({ "botIds": [a.id, w.id], "reviewerBotId": c.id }),
        &runner,
    );
    let out = exec.state.runs["g"].output.clone().unwrap();
    assert_eq!(out["verdict"], "pass", "{out}");
    assert_eq!(out["turns"].as_u64(), Some(3));
    assert_eq!(runner.bot_order(), vec![a.id.clone(), w.id.clone(), c.id.clone()]);
    let tr = out["transcript"].as_array().unwrap();
    assert_eq!(tr.len(), 3);
    assert_eq!(tr[2]["kind"], "review");
    assert_eq!(tr[2]["botId"], c.id.as_str());
}

// ---------------------------------------------------------------------------
// maxTurns
// ---------------------------------------------------------------------------

#[test]
fn group_chat_max_turns_stops_the_group() {
    let (store, project, b) = setup("max-turns", &["策划", "写码", "验收"]);
    let (a, w, c) = (&b[0], &b[1], &b[2]);
    let runner = SeqRunner::new()
        .text(a, "方案")
        .text(w, "代码")
        .text(c, "VERDICT: PASS");

    let exec = run_group(
        &store,
        &project,
        json!({ "botIds": [a.id, w.id, c.id], "reviewerBotId": c.id, "maxTurns": 2 }),
        &runner,
    );
    let out = exec.state.runs["g"].output.clone().unwrap();
    assert_eq!(out["verdict"], "max_turns", "{out}");
    assert_eq!(out["turns"].as_u64(), Some(2), "{out}");
    assert_eq!(runner.bot_order(), vec![a.id.clone(), w.id.clone()], "reviewer never ran");
    assert!(out["warnings"][0].as_str().unwrap().contains("maxTurns=2 reached"), "{out}");
    assert_eq!(exec.state.dispatches, 2, "the turn that hit the cap was not charged");
}

#[test]
fn group_chat_mention_ping_pong_hits_the_clamped_turn_ceiling() {
    let (store, project, b) = setup("pingpong", &["策划", "写码"]);
    let (a, w) = (&b[0], &b[1]);
    let runner = SeqRunner::new()
        .always(a, "@写码 你接着写")
        .always(w, "@策划 你再看一眼");

    let exec = run_group(
        &store,
        &project,
        json!({ "botIds": [a.id, w.id], "maxTurns": 999 }),
        &runner,
    );
    let out = exec.state.runs["g"].output.clone().unwrap();
    assert_eq!(out["verdict"], "max_turns", "{out}");
    // maxTurns is clamped to the hard ceiling 24
    assert_eq!(out["turns"].as_u64(), Some(24), "{out}");
    assert!(out["warnings"][0].as_str().unwrap().contains("maxTurns=24 reached"), "{out}");
    assert_eq!(exec.state.dispatches, 24, "dispatches == turns");
    let order = runner.bot_order();
    assert_eq!(order.len(), 24);
    assert_eq!(order[0], a.id);
    assert_eq!(order[1], w.id);
    assert_eq!(order[2], a.id);
    assert_eq!(order[23], w.id);
    // the @mention routing kept the ping-pong alive instead of letting the ring drain
    assert_eq!(out["transcript"].as_array().unwrap().len(), 24);
}

// ---------------------------------------------------------------------------
// responder routing
// ---------------------------------------------------------------------------

#[test]
fn group_chat_mention_skips_ahead_in_the_ring() {
    let (store, project, b) = setup("mention", &["策划", "写码", "验收"]);
    let (a, w, c) = (&b[0], &b[1], &b[2]);
    // A pulls C forward; after C the remaining ring order is B
    let runner = SeqRunner::new()
        .text(a, "方案\n@验收 先看看方案")
        .text(c, "验收意见：方向 OK")
        .text(w, "代码");

    let exec = run_group(
        &store,
        &project,
        json!({ "botIds": [a.id, w.id, c.id] }),
        &runner,
    );
    let out = exec.state.runs["g"].output.clone().unwrap();
    assert_eq!(out["verdict"], "no_reviewer", "{out}");
    assert_eq!(out["turns"].as_u64(), Some(3));
    assert_eq!(
        runner.bot_order(),
        vec![a.id.clone(), c.id.clone(), w.id.clone()],
        "@mention moved 验收 ahead of 写码"
    );
}

#[test]
fn group_chat_lead_mode_next_line_routes_the_speaker() {
    let (store, project, b) = setup("lead", &["主持", "写码", "验收"]);
    let (l, w, c) = (&b[0], &b[1], &b[2]);
    let runner = SeqRunner::new()
        .text(l, "方案：先写代码再验收\nNEXT: 验收")
        .text(c, "先验收什么？")
        .text(w, "代码");

    let exec = run_group(
        &store,
        &project,
        json!({ "botIds": [l.id, w.id, c.id], "mode": "lead", "leadBotId": l.id }),
        &runner,
    );
    let out = exec.state.runs["g"].output.clone().unwrap();
    assert_eq!(out["verdict"], "no_reviewer", "{out}");
    assert_eq!(out["turns"].as_u64(), Some(3));
    // lead opens the round and its NEXT: line pulls 验收 to the front; 验收 is not the lead so
    // its own text cannot re-route, and 写码 stays last
    assert_eq!(
        runner.bot_order(),
        vec![l.id.clone(), c.id.clone(), w.id.clone()],
        "NEXT: routed 验收 ahead of 写码"
    );
}

#[test]
fn group_chat_lead_mode_without_next_line_keeps_the_ring() {
    let (store, project, b) = setup("lead-plain", &["主持", "写码", "验收"]);
    let (l, w, c) = (&b[0], &b[1], &b[2]);
    let runner = SeqRunner::new().text(l, "方案，没点名谁下一位").text(w, "代码").text(c, "验收");

    let exec = run_group(
        &store,
        &project,
        json!({ "botIds": [l.id, w.id, c.id], "mode": "lead" }),
        &runner,
    );
    let out = exec.state.runs["g"].output.clone().unwrap();
    assert_eq!(out["verdict"], "no_reviewer", "{out}");
    assert_eq!(out["turns"].as_u64(), Some(3));
    assert_eq!(runner.bot_order(), vec![l.id.clone(), w.id.clone(), c.id.clone()]);
}

#[test]
fn group_chat_auto_mode_decider_picks_the_next_speaker() {
    let (store, project, b) = setup("auto", &["策划", "写码", "验收", "主持"]);
    let (a, w, c, d) = (&b[0], &b[1], &b[2], &b[3]);
    // D picks #2 (验收) the first time; the second answer ("ok") is unusable -> fail open
    let runner = SeqRunner::new()
        .text(a, "方案初稿")
        .text(d, "2")
        .text(c, "验收意见：可以")
        .text(w, "代码");

    let exec = run_group(
        &store,
        &project,
        json!({
            "botIds": [a.id, w.id, c.id],
            "mode": "auto",
            "deciderBotId": d.id
        }),
        &runner,
    );
    let out = exec.state.runs["g"].output.clone().unwrap();
    assert_eq!(out["verdict"], "no_reviewer", "{out}");
    // A, decider(#2), C, decider(ok -> fail open), B
    assert_eq!(out["turns"].as_u64(), Some(5), "{out}");
    // decider turns are turns too: 3 member turns + 2 completed decider turns
    assert_eq!(out["ok"].as_u64(), Some(5), "{out}");
    assert_eq!(out["failed"].as_u64(), Some(0), "{out}");
    assert_eq!(
        out["turns"].as_u64().unwrap(),
        out["ok"].as_u64().unwrap() + out["failed"].as_u64().unwrap(),
        "turns == ok + failed"
    );
    assert_eq!(
        runner.bot_order(),
        vec![a.id.clone(), d.id.clone(), c.id.clone(), d.id.clone(), w.id.clone()],
        "decider picked 验收 ahead of 写码"
    );
    assert_eq!(exec.state.dispatches, 5, "the decider turns are charged too");

    // the decider prompt lists the remaining members with numbers + the "all" option
    let d1 = &runner.calls_for(&d.id)[0];
    assert!(d1.contains("1. 写码"), "{d1}");
    assert!(d1.contains("2. 验收"), "{d1}");
    assert!(d1.contains("3. 全部按顺序发言"), "{d1}");
    assert!(d1.contains("只回复一个编号"), "{d1}");
    assert!(d1.contains("刚才发言的是："), "{d1}");

    // decider turns are not part of the transcript
    let tr = out["transcript"].as_array().unwrap();
    assert_eq!(tr.len(), 3);
    assert_eq!(tr[0]["botId"], a.id.as_str());
    assert_eq!(tr[1]["botId"], c.id.as_str());
    assert_eq!(tr[2]["botId"], w.id.as_str());

    // the second, unusable answer failed open with a warning
    let warnings = out["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{out}");
    assert!(
        warnings[0].as_str().unwrap().contains("gave no usable choice; fell back to round-robin"),
        "{out}"
    );
    let picks = events_of(&store, &project.id, "node.group_decider");
    assert!(picks.iter().any(|t| t == "picked #2"), "{picks:?}");
    assert!(
        picks.iter().any(|t| t.contains("no usable choice")),
        "{picks:?}"
    );
}

#[test]
fn group_chat_auto_mode_all_option_keeps_the_order() {
    let (store, project, b) = setup("auto-all", &["策划", "写码", "验收", "主持"]);
    let (a, w, c, d) = (&b[0], &b[1], &b[2], &b[3]);
    // first answer = N+1 ("everyone in order"), second = #1 (the only remaining member)
    let runner = SeqRunner::new()
        .text(a, "方案")
        .text(d, "3")
        .text(w, "代码")
        .text(d, "1")
        .text(c, "验收");

    let exec = run_group(
        &store,
        &project,
        json!({
            "botIds": [a.id, w.id, c.id],
            "mode": "auto",
            "deciderBotId": d.id
        }),
        &runner,
    );
    let out = exec.state.runs["g"].output.clone().unwrap();
    assert_eq!(out["verdict"], "no_reviewer", "{out}");
    assert_eq!(out["turns"].as_u64(), Some(5), "{out}");
    assert_eq!(
        runner.bot_order(),
        vec![a.id.clone(), d.id.clone(), w.id.clone(), d.id.clone(), c.id.clone()],
        "N+1 kept the ring order"
    );
    assert!(out["warnings"].as_array().unwrap().is_empty(), "{out}");
    let picks = events_of(&store, &project.id, "node.group_decider");
    assert!(picks.iter().any(|t| t == "picked all remaining members"), "{picks:?}");
    assert!(picks.iter().any(|t| t == "picked #1"), "{picks:?}");
}

#[test]
fn group_chat_auto_mode_without_decider_stays_round_robin() {
    let (store, project, b) = setup("auto-nodec", &["策划", "写码", "验收"]);
    let (a, w, c) = (&b[0], &b[1], &b[2]);
    let runner = SeqRunner::new().text(a, "方案").text(w, "代码").text(c, "验收");

    let exec = run_group(
        &store,
        &project,
        json!({ "botIds": [a.id, w.id, c.id], "mode": "auto" }),
        &runner,
    );
    let out = exec.state.runs["g"].output.clone().unwrap();
    assert_eq!(out["verdict"], "no_reviewer", "{out}");
    assert_eq!(out["turns"].as_u64(), Some(3));
    assert_eq!(runner.bot_order(), vec![a.id.clone(), w.id.clone(), c.id.clone()]);
    assert!(out["warnings"].as_array().unwrap().is_empty(), "{out}");
    assert!(events_of(&store, &project.id, "node.group_decider").is_empty());
}

// ---------------------------------------------------------------------------
// delegation
// ---------------------------------------------------------------------------

#[test]
fn group_chat_delegation_runs_the_target_on_a_fresh_thread() {
    let (store, project, b) = setup("delegate", &["策划", "外援"]);
    let (a, d) = (&b[0], &b[1]);
    let runner = SeqRunner::new()
        .text(a, "方案：做 X\nDELEGATE: 外援 | 查一下竞品资料")
        .text(d, "资料：竞品 A/B 都在用圆桌");

    let exec = run_group(
        &store,
        &project,
        json!({ "botIds": [a.id], "delegateBotIds": [d.id] }),
        &runner,
    );
    let out = exec.state.runs["g"].output.clone().unwrap();
    assert_eq!(out["verdict"], "no_reviewer", "{out}");
    assert_eq!(out["turns"].as_u64(), Some(2), "{out}");
    assert_eq!(out["ok"].as_u64(), Some(2));
    assert_eq!(out["failed"].as_u64(), Some(0));
    assert_eq!(exec.state.dispatches, 2, "the delegate turn is charged");
    assert_eq!(runner.bot_order(), vec![a.id.clone(), d.id.clone()]);

    // the delegate runs on a fresh thread: its own task only, no group transcript
    let d_prompt = &runner.calls_for(&d.id)[0];
    assert!(d_prompt.contains("[群聊委派]"), "{d_prompt}");
    assert!(d_prompt.contains("群成员「策划」"), "{d_prompt}");
    assert!(d_prompt.contains("查一下竞品资料"), "{d_prompt}");
    assert!(!d_prompt.contains("## 群聊记录"), "{d_prompt}");

    let tr = out["transcript"].as_array().unwrap();
    assert_eq!(tr.len(), 2);
    assert_eq!(tr[1]["kind"], "delegate");
    assert_eq!(tr[1]["delegatedBy"], a.id.as_str());
    assert_eq!(tr[1]["botId"], d.id.as_str());
    assert_eq!(tr[1]["text"], "资料：竞品 A/B 都在用圆桌");
    assert_eq!(tr[1]["round"].as_u64(), Some(1));

    let dels = out["delegations"].as_array().unwrap();
    assert_eq!(dels.len(), 1, "{out}");
    assert_eq!(dels[0]["by"], a.id.as_str());
    assert_eq!(dels[0]["to"], d.id.as_str());
    assert_eq!(dels[0]["status"], "done");

    let text = out["out"].as_str().unwrap();
    assert!(
        text.contains(&format!("· 委派自 {}", a.id)),
        "the transcript renders the delegator: {text}"
    );

    let files = artifacts(&store, &project.id);
    assert!(
        files.contains(&format!("g-r1-t2-del-{}-1.md", d.id)),
        "delegate artifact is tagged `del`: {files:?}"
    );
    let de = events_of(&store, &project.id, "node.group_delegate");
    assert!(de.iter().any(|t| t.starts_with(&format!("from {}", a.id))), "{de:?}");
}

#[test]
fn group_chat_delegate_by_id_and_a_failing_delegate_is_recorded() {
    let (store, project, b) = setup("delegate-fail", &["策划", "外援"]);
    let (a, d) = (&b[0], &b[1]);
    let runner = SeqRunner::new()
        .text(a, "方案\nDELEGATE: 外援 | 查资料")
        .fail(d, "runner down");

    let exec = run_group(&store, &project, json!({ "botIds": [a.id] }), &runner);
    let out = exec.state.runs["g"].output.clone().unwrap();
    assert_eq!(out["turns"].as_u64(), Some(2), "{out}");
    assert_eq!(out["ok"].as_u64(), Some(1));
    assert_eq!(out["failed"].as_u64(), Some(1));
    assert_eq!(out["verdict"], "no_reviewer", "the group itself still finishes: {out}");
    let tr = out["transcript"].as_array().unwrap();
    assert_eq!(tr[1]["kind"], "delegate");
    assert_eq!(tr[1]["status"], "failed");
    assert!(tr[1]["error"].as_str().unwrap().contains("runner down"), "{out}");
    assert_eq!(out["delegations"][0]["status"], "failed");
    assert!(out["out"].as_str().unwrap().contains("（未回复：runner down）"), "{out}");
}

#[test]
fn group_chat_delegate_rejections_are_warned_not_run() {
    // (a) unknown bot
    {
        let (store, project, b) = setup("del-unknown", &["策划"]);
        let a = &b[0];
        let runner = SeqRunner::new().text(a, "方案\nDELEGATE: 幽灵 | 做点事");
        let exec = run_group(&store, &project, json!({ "botIds": [a.id] }), &runner);
        let out = exec.state.runs["g"].output.clone().unwrap();
        assert_eq!(out["turns"].as_u64(), Some(1), "{out}");
        assert!(out["delegations"].as_array().unwrap().is_empty(), "{out}");
        let w = out["warnings"][0].as_str().unwrap();
        assert!(w.contains("delegate from") && w.contains("skipped: unknown bot 幽灵"), "{out}");
        let ev = events_of(&store, &project.id, "node.group_delegate");
        assert!(ev.iter().any(|t| t.starts_with("skipped: unknown bot")), "{ev:?}");
    }
    // (b) disabled target
    {
        let (store, project, b) = setup("del-disabled", &["策划", "外援"]);
        let (a, d) = (&b[0], &b[1]);
        update_bot(&store, &d.id, BotPatch { enabled: Some(false), ..Default::default() }, 1_700).unwrap();
        let runner = SeqRunner::new().text(a, "方案\nDELEGATE: 外援 | 做点事");
        let exec = run_group(&store, &project, json!({ "botIds": [a.id] }), &runner);
        let out = exec.state.runs["g"].output.clone().unwrap();
        assert_eq!(out["turns"].as_u64(), Some(1), "{out}");
        let w = out["warnings"][0].as_str().unwrap();
        assert!(w.contains(&format!("bot {} is disabled", d.id)), "{out}");
    }
    // (c) target outside delegateBotIds whitelist
    {
        let (store, project, b) = setup("del-whitelist", &["策划", "外援", "另一个"]);
        let (a, d, e) = (&b[0], &b[1], &b[2]);
        let runner = SeqRunner::new().text(a, "方案\nDELEGATE: 外援 | 做点事");
        let exec = run_group(
            &store,
            &project,
            json!({ "botIds": [a.id], "delegateBotIds": [e.id] }),
            &runner,
        );
        let out = exec.state.runs["g"].output.clone().unwrap();
        assert_eq!(out["turns"].as_u64(), Some(1), "{out}");
        let w = out["warnings"][0].as_str().unwrap();
        assert!(w.contains(&format!("bot {} is not in delegateBotIds", d.id)), "{out}");
    }
    // (d) maxTurns already reached
    {
        let (store, project, b) = setup("del-maxturns", &["策划", "外援"]);
        let (a, d) = (&b[0], &b[1]);
        let runner = SeqRunner::new().text(a, "方案\nDELEGATE: 外援 | 做点事");
        let exec = run_group(
            &store,
            &project,
            json!({ "botIds": [a.id], "delegateBotIds": [d.id], "maxTurns": 1 }),
            &runner,
        );
        let out = exec.state.runs["g"].output.clone().unwrap();
        assert_eq!(out["turns"].as_u64(), Some(1), "{out}");
        assert_eq!(runner.bot_order(), vec![a.id.clone()], "the delegate never ran");
        let w = out["warnings"][0].as_str().unwrap();
        assert!(w.contains("skipped: maxTurns=1 reached"), "{out}");
    }
}

#[test]
fn group_chat_delegate_by_bot_id_works_too() {
    let (store, project, b) = setup("del-byid", &["策划", "外援"]);
    let (a, d) = (&b[0], &b[1]);
    let runner = SeqRunner::new()
        .text(a, format!("方案\nDELEGATE: {} | 查资料", d.id).as_str())
        .text(d, "资料结果");
    let exec = run_group(&store, &project, json!({ "botIds": [a.id] }), &runner);
    let out = exec.state.runs["g"].output.clone().unwrap();
    assert_eq!(out["turns"].as_u64(), Some(2), "{out}");
    assert_eq!(out["delegations"][0]["to"], d.id.as_str());
    assert_eq!(out["delegations"][0]["status"], "done");
}

// ---------------------------------------------------------------------------
// member resolution + config errors
// ---------------------------------------------------------------------------

#[test]
fn group_chat_skips_unknown_and_disabled_members() {
    let (store, project, b) = setup("skipped", &["策划", "休眠"]);
    let (a, d) = (&b[0], &b[1]);
    update_bot(&store, &d.id, BotPatch { enabled: Some(false), ..Default::default() }, 1_700).unwrap();
    let runner = SeqRunner::new().text(a, "方案");

    let exec = run_group(
        &store,
        &project,
        json!({ "botIds": [a.id, "bot-ghost", d.id, a.id] }),
        &runner,
    );
    let out = exec.state.runs["g"].output.clone().unwrap();
    assert_eq!(out["verdict"], "no_reviewer", "{out}");
    assert_eq!(out["turns"].as_u64(), Some(1), "duplicate member deduped, {out}");
    assert_eq!(runner.bot_order(), vec![a.id.clone()]);
    let skipped = out["skipped"].as_array().unwrap();
    assert_eq!(skipped.len(), 2, "{out}");
    assert_eq!(skipped[0]["botId"], "bot-ghost");
    assert_eq!(skipped[0]["reason"], "unknown");
    assert_eq!(skipped[1]["botId"], d.id.as_str());
    assert_eq!(skipped[1]["reason"], "disabled");
    assert_eq!(out["transcript"].as_array().unwrap().len(), 1);
}

#[test]
fn group_chat_config_errors_fail_on_the_first_attempt() {
    let (store, project, b) = setup("config-errors", &["策划", "休眠"]);
    let (a, d) = (&b[0], &b[1]);
    update_bot(&store, &d.id, BotPatch { enabled: Some(false), ..Default::default() }, 1_700).unwrap();
    let runner = SeqRunner::new();
    let cases: Vec<(serde_json::Value, &str)> = vec![
        (json!({}), "config.botIds is required"),
        (json!({ "botIds": [] }), "config.botIds is required"),
        (json!({ "botIds": "nope" }), "config.botIds must be an array of bot ids"),
        (json!({ "botIds": [1] }), "config.botIds must contain only bot id strings"),
        (json!({ "botIds": ["bot-ghost"] }), "no runnable member"),
        (json!({ "botIds": [d.id] }), "no runnable member"),
        (json!({ "botIds": [a.id], "mode": "swarm" }), "config.mode must be round_robin | lead | auto"),
        (json!({ "botIds": [a.id], "leadBotId": "bot-ghost" }), "leadBotId bot-ghost is not a runnable member"),
        (json!({ "botIds": [a.id], "leadBotId": d.id }), "leadBotId"),
        (json!({ "botIds": [a.id], "deciderBotId": "bot-ghost" }), "unknown decider bot"),
        (json!({ "botIds": [a.id], "deciderBotId": d.id }), "decider bot"),
        (json!({ "botIds": [a.id], "reviewerBotId": "bot-ghost" }), "unknown reviewer bot"),
        (json!({ "botIds": [a.id], "reviewerBotId": d.id }), "reviewer bot"),
        (json!({ "botIds": [a.id], "reworkFrom": "bot-ghost" }), "reworkFrom bot-ghost is not a runnable member"),
        (json!({ "botIds": [a.id], "delegateBotIds": "x" }), "config.delegateBotIds must be an array"),
        (json!({ "botIds": [a.id], "delegateBotIds": [1] }), "must contain only bot id strings"),
    ];
    for (i, (config, needle)) in cases.iter().enumerate() {
        let tag = format!("case {i}: {config}");
        set_graph(&store, &project.id, group_graph(config.clone()));
        let mut exec = exec_for(&store, &project.id);
        exec.start(4_000, &runner).unwrap();
        assert_eq!(exec.state.runs["g"].state, NodeState::Failed, "{tag}");
        assert_eq!(exec.state.runs["g"].attempt, 1, "{tag}: no retry attempt was started");
        let err = exec.state.runs["g"].error.clone().unwrap_or_default();
        assert!(err.contains(needle), "{tag}: {err}");
        assert_eq!(exec.state.dispatches, 1, "{tag}: the retry was not charged");
        assert_eq!(retrying_events(&store, &project.id), 0, "{tag}: no node.retrying");
        assert!(exec.state.failed, "{tag}");
    }
    assert_eq!(runner.total(), 0, "a config error never dispatches a bot");
}

// ---------------------------------------------------------------------------
// failed turns / retries / cancel / cache
// ---------------------------------------------------------------------------

#[test]
fn group_chat_failed_turn_is_recorded_and_the_group_continues() {
    // (a) runner error on the middle member
    {
        let (store, project, b) = setup("turn-err", &["策划", "写码", "验收"]);
        let (a, w, c) = (&b[0], &b[1], &b[2]);
        let runner = SeqRunner::new()
            .text(a, "方案")
            .fail(w, "network down")
            .text(c, "VERDICT: PASS");
        let exec = run_group(
            &store,
            &project,
            json!({ "botIds": [a.id, w.id, c.id], "reviewerBotId": c.id }),
            &runner,
        );
        let out = exec.state.runs["g"].output.clone().unwrap();
        assert_eq!(out["verdict"], "pass", "{out}");
        assert_eq!(out["turns"].as_u64(), Some(3));
        assert_eq!(out["ok"].as_u64(), Some(2));
        assert_eq!(out["failed"].as_u64(), Some(1));
        assert_eq!(exec.state.runs["g"].state, NodeState::Done);
        let tr = out["transcript"].as_array().unwrap();
        assert_eq!(tr.len(), 3);
        assert_eq!(tr[1]["status"], "failed");
        assert!(tr[1]["error"].as_str().unwrap().contains("network down"), "{out}");
        assert_eq!(tr[2]["kind"], "review");
        assert_eq!(tr[2]["verdict"], "pass");
        let text = out["out"].as_str().unwrap();
        assert!(text.contains("## 第1轮 · 写码（worker） · 失败"), "{text}");
        assert!(text.contains("（未回复：network down）"), "{text}");
        assert_eq!(exec.state.dispatches, 3);
    }
    // (b) an empty reply is a failed turn too (and writes no artifact)
    {
        let (store, project, b) = setup("turn-empty", &["策划", "写码"]);
        let (a, w) = (&b[0], &b[1]);
        let runner = SeqRunner::new().text(a, "方案").text(w, "");
        let exec = run_group(&store, &project, json!({ "botIds": [a.id, w.id] }), &runner);
        let out = exec.state.runs["g"].output.clone().unwrap();
        assert_eq!(out["verdict"], "no_reviewer", "{out}");
        assert_eq!(out["turns"].as_u64(), Some(2));
        assert_eq!(out["ok"].as_u64(), Some(1));
        assert_eq!(out["failed"].as_u64(), Some(1));
        let tr = out["transcript"].as_array().unwrap();
        assert_eq!(tr[1]["status"], "failed");
        assert_eq!(tr[1]["error"], "empty reply");
        assert_eq!(artifacts(&store, &project.id).len(), 1, "the empty turn wrote no artifact");
    }
}

#[test]
fn group_chat_all_turns_failed_is_retryable() {
    let (store, project, b) = setup("all-failed", &["策划", "写码"]);
    let (a, w) = (&b[0], &b[1]);
    let runner = SeqRunner::new()
        .fail(a, "boom")
        .fail(w, "boom")
        .fail(a, "boom")
        .fail(w, "boom");

    set_graph(&store, &project.id, group_graph(json!({ "botIds": [a.id, w.id] })));
    let mut exec = exec_for(&store, &project.id);
    exec.start(3_000, &runner).unwrap();
    assert_eq!(exec.state.runs["g"].state, NodeState::Failed);
    assert_eq!(exec.state.runs["g"].attempt, 2, "one retry was spent");
    let err = exec.state.runs["g"].error.clone().unwrap();
    assert!(err.contains("all 2 turn(s) failed"), "{err}");
    assert_eq!(exec.state.dispatches, 4, "2 turns x 2 attempts");
    assert_eq!(retrying_events(&store, &project.id), 1);
    assert_eq!(runner.total(), 4);
    assert!(exec.state.runs["g"].output.is_none());
    assert!(exec.state.failed);
}

/// Cancels the run while answering the `at_call`-th dispatch.
struct CancelRunner {
    store: Store,
    project_id: String,
    at_call: usize,
    calls: RefCell<usize>,
}

impl NodeRunner for CancelRunner {
    fn run(&self, _req: &NodeRequest) -> Result<NodeOutput, String> {
        let mut n = self.calls.borrow_mut();
        *n += 1;
        if *n == self.at_call {
            self.store.request_cancel(&self.project_id).unwrap();
        }
        Ok(NodeOutput::reply(format!("第{n}次回复")))
    }
}

#[test]
fn group_chat_cancel_between_turns_stops_the_group() {
    let (store, project, b) = setup("cancel", &["策划", "写码", "验收"]);
    let (a, w, c) = (&b[0], &b[1], &b[2]);
    let runner = CancelRunner {
        store: store.clone(),
        project_id: project.id.clone(),
        at_call: 1,
        calls: RefCell::new(0),
    };
    set_graph(
        &store,
        &project.id,
        group_graph(json!({ "botIds": [a.id, w.id, c.id], "reviewerBotId": c.id })),
    );
    let mut exec = exec_for(&store, &project.id);
    exec.start(3_000, &runner).unwrap();
    assert!(exec.state.cancelled, "the run is cancelled");
    assert_eq!(exec.state.runs["g"].state, NodeState::Cancelled);
    assert_eq!(*runner.calls.borrow(), 1, "the next turn never dispatched");
    assert!(exec.state.runs["g"].output.is_none(), "no partial output is fed back");
    assert_eq!(artifacts(&store, &project.id).len(), 1, "only turn 1 wrote an artifact");
    assert!(!store.cancel_requested(&project.id), "the flag is cleared after the run");
}

#[test]
fn group_chat_degrades_are_not_cached_successes_are() {
    // (a) a run that lost a turn must not be replayed from cache
    {
        let (store, project, b) = setup("cache-degraded", &["策划", "写码"]);
        let (a, w) = (&b[0], &b[1]);
        let cfg = json!({ "botIds": [a.id, w.id] });
        let r1 = SeqRunner::new().text(a, "方案").fail(w, "boom");
        let exec = run_group(&store, &project, cfg.clone(), &r1);
        let out1 = exec.state.runs["g"].output.clone().unwrap();
        assert_eq!(out1["failed"].as_u64(), Some(1), "{out1}");

        // change the graph (an unrelated disconnected node) so state.json is dropped while
        // cache.json stays: `g` keeps its cache key
        set_graph(
            &store,
            &project.id,
            Graph {
                nodes: vec![
                    node("g", NodeKind::GroupChat, cfg),
                    node("z", NodeKind::InputText, json!({ "text": "无关" })),
                ],
                edges: vec![],
            },
        );
        let r2 = SeqRunner::new().text(a, "方案").text(w, "这次成功了");
        let mut exec2 = exec_for(&store, &project.id);
        exec2.start(3_500, &r2).unwrap();
        assert_eq!(r2.calls_on("g"), 2, "the degraded run was not served from cache");
        let out2 = exec2.state.runs["g"].output.clone().unwrap();
        assert_eq!(out2["failed"].as_u64(), Some(0), "{out2}");
        assert_eq!(out2["ok"].as_u64(), Some(2), "{out2}");
        assert!(out2["out"].as_str().unwrap().contains("这次成功了"), "{out2}");
    }
    // (b) a clean run is cached: same graph, same config, same inputs -> no bot call
    {
        let (store, project, b) = setup("cache-clean", &["策划", "写码"]);
        let (a, w) = (&b[0], &b[1]);
        let cfg = json!({ "botIds": [a.id, w.id] });
        let r1 = SeqRunner::new().text(a, "原始方案").text(w, "原始代码");
        let exec = run_group(&store, &project, cfg.clone(), &r1);
        let out1 = exec.state.runs["g"].output.clone().unwrap();
        assert_eq!(out1["failed"].as_u64(), Some(0), "{out1}");

        set_graph(
            &store,
            &project.id,
            Graph {
                nodes: vec![
                    node("g", NodeKind::GroupChat, cfg),
                    node("z", NodeKind::InputText, json!({ "text": "无关" })),
                ],
                edges: vec![],
            },
        );
        let r2 = SeqRunner::new().text(a, "改过的方案").text(w, "改过的代码");
        let mut exec2 = exec_for(&store, &project.id);
        exec2.start(3_500, &r2).unwrap();
        assert_eq!(r2.calls_on("g"), 0, "the clean run came from the cache");
        let out2 = exec2.state.runs["g"].output.clone().unwrap();
        assert_eq!(out2["turns"].as_u64(), Some(2), "{out2}");
        let text = out2["out"].as_str().unwrap();
        assert!(text.contains("原始方案"), "{text}");
        assert!(!text.contains("改过的方案"), "{text}");
        assert!(
            events_of(&store, &project.id, "node.cache_hit")
                .iter()
                .any(|_| true),
            "a cache hit event was recorded"
        );
    }
}

// ---------------------------------------------------------------------------
// catalog defaults
// ---------------------------------------------------------------------------

#[test]
fn group_chat_catalog_default_config_matches_the_executor() {
    let info = node_catalog()
        .into_iter()
        .find(|k| k.kind == "group_chat")
        .expect("group_chat is in the catalog");
    assert_eq!(info.label, "Bot 群聊（圆桌）");
    assert!(info.executable);
    let inputs: Vec<&str> = info.inputs.iter().map(|p| p.name.as_str()).collect();
    let outputs: Vec<&str> = info.outputs.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(inputs, vec!["task", "context"]);
    assert_eq!(outputs, vec!["out", "transcript"]);
    let def = &info.default_config;
    assert_eq!(def["allBots"], false, "rev67w11: allBots defaults to off in the catalog");
    assert_eq!(def["botIds"], json!([]));
    assert_eq!(def["mode"], "round_robin");
    assert_eq!(def["leadBotId"], "");
    assert_eq!(def["deciderBotId"], "");
    assert_eq!(def["reviewerBotId"], "");
    assert_eq!(def["reworkFrom"], "");
    assert_eq!(def["maxReworks"], 3);
    assert_eq!(def["maxTurns"], 12);
    assert_eq!(def["delegateBotIds"], json!([]));

    // the default config (with members filled in) runs as a plain round-robin group
    let (store, project, b) = setup("defaults", &["策划", "写码"]);
    let (a, w) = (&b[0], &b[1]);
    let mut cfg = def.clone();
    cfg["botIds"] = json!([a.id, w.id]);
    let runner = SeqRunner::new().text(a, "方案").text(w, "代码");
    let exec = run_group(&store, &project, cfg, &runner);
    let out = exec.state.runs["g"].output.clone().unwrap();
    assert_eq!(out["verdict"], "no_reviewer", "{out}");
    assert_eq!(out["turns"].as_u64(), Some(2));
    assert_eq!(runner.bot_order(), vec![a.id.clone(), w.id.clone()]);
}

// ---------------------------------------------------------------------------
// rev52 fixes: mid-list reviewer / decider accounting / long upstream context
// ---------------------------------------------------------------------------

#[test]
fn group_chat_reviewer_in_the_middle_still_lets_every_member_speak() {
    let (store, project, b) = setup("mid-reviewer", &["策划", "写码", "验收"]);
    let (a, w, c) = (&b[0], &b[1], &b[2]);
    // reviewer = 写码 sits in the middle of botIds: the ring runs 策划 → 验收, then the reviewer
    let runner = SeqRunner::new()
        .text(a, "方案")
        .text(c, "验收先看：缺测试")
        .text(w, "代码 + 测试\nVERDICT: PASS");
    let exec = run_group(
        &store,
        &project,
        json!({ "botIds": [a.id, w.id, c.id], "reviewerBotId": w.id }),
        &runner,
    );
    let out = exec.state.runs["g"].output.clone().unwrap();
    assert_eq!(out["verdict"], "pass", "{out}");
    assert_eq!(out["turns"].as_u64(), Some(3), "{out}");
    assert_eq!(
        runner.bot_order(),
        vec![a.id.clone(), c.id.clone(), w.id.clone()],
        "every member speaks once, the reviewer closes the round"
    );
    let tr = out["transcript"].as_array().unwrap();
    assert_eq!(tr.len(), 3);
    assert_eq!(tr[2]["kind"], "review");
    assert_eq!(tr[2]["botId"], w.id.as_str());
    assert_eq!(exec.state.dispatches, 3);

    // reviewer = first member: the worst case of the old "stop at the reviewer" loop (only the
    // reviewer ever spoke). Now the other two speak first and the reviewer still closes.
    let runner2 = SeqRunner::new()
        .text(w, "代码")
        .text(c, "验收意见")
        .text(a, "方案定稿\nVERDICT: PASS");
    let exec2 = run_group(
        &store,
        &project,
        json!({ "botIds": [a.id, w.id, c.id], "reviewerBotId": a.id }),
        &runner2,
    );
    let out2 = exec2.state.runs["g"].output.clone().unwrap();
    assert_eq!(out2["verdict"], "pass", "{out2}");
    assert_eq!(out2["turns"].as_u64(), Some(3), "{out2}");
    assert_eq!(
        runner2.bot_order(),
        vec![w.id.clone(), c.id.clone(), a.id.clone()],
        "the ring starts after the reviewer and ends on it"
    );
}

#[test]
fn group_chat_decider_turn_failure_is_counted_and_fails_open() {
    let (store, project, b) = setup("auto-dec-fail", &["策划", "写码", "验收", "主持"]);
    let (a, w, c, d) = (&b[0], &b[1], &b[2], &b[3]);
    let runner = SeqRunner::new()
        .text(a, "方案初稿")
        .fail(d, "decider timeout")
        .text(w, "代码")
        .text(c, "验收意见");
    let exec = run_group(
        &store,
        &project,
        json!({ "botIds": [a.id, w.id, c.id], "mode": "auto", "deciderBotId": d.id }),
        &runner,
    );
    let out = exec.state.runs["g"].output.clone().unwrap();
    assert_eq!(out["verdict"], "no_reviewer", "{out}");
    // 3 member turns + 2 decider turns (one per non-final member turn), the first one failed
    assert_eq!(out["turns"].as_u64(), Some(5), "{out}");
    assert_eq!(out["ok"].as_u64(), Some(4), "{out}");
    assert_eq!(out["failed"].as_u64(), Some(1), "{out}");
    assert_eq!(
        out["turns"].as_u64().unwrap(),
        out["ok"].as_u64().unwrap() + out["failed"].as_u64().unwrap(),
        "turns == ok + failed"
    );
    let warnings = out["warnings"].as_array().unwrap();
    assert!(
        warnings
            .iter()
            .any(|w| w.as_str().unwrap_or("").contains("decider")
                && w.as_str().unwrap_or("").contains("turn failed")),
        "{out}"
    );
    // the failed decider turn fell open to round-robin: A → B → C
    assert_eq!(
        runner.bot_order(),
        vec![
            a.id.clone(),
            d.id.clone(),
            w.id.clone(),
            d.id.clone(),
            c.id.clone()
        ]
    );
    // a degraded run (failed > 0) is never cached: drop state.json, keep cache.json, re-run
    let cfg = json!({ "botIds": [a.id, w.id, c.id], "mode": "auto", "deciderBotId": d.id });
    set_graph(
        &store,
        &project.id,
        Graph {
            nodes: vec![
                node("g", NodeKind::GroupChat, cfg),
                node("z", NodeKind::InputText, json!({ "text": "无关" })),
            ],
            edges: vec![],
        },
    );
    let runner2 = SeqRunner::new()
        .text(a, "方案")
        .text(d, "1")
        .text(w, "代码")
        .text(d, "1")
        .text(c, "验收");
    let mut exec2 = exec_for(&store, &project.id);
    exec2.start(3_500, &runner2).unwrap();
    assert_eq!(runner2.calls_on("g"), 5, "the degraded run was not served from cache");
    let out2 = exec2.state.runs["g"].output.clone().unwrap();
    assert_eq!(out2["failed"].as_u64(), Some(0), "{out2}");
    assert_eq!(out2["ok"].as_u64(), Some(5), "{out2}");
}

#[test]
fn group_chat_long_upstream_context_keeps_the_transcript_in_the_prompt() {
    let (store, project, b) = setup("long-ctx", &["策划", "写码"]);
    let (a, w) = (&b[0], &b[1]);
    // 6000 chars of upstream text: longer than MAX_ARTIFACT_CHARS (4000)
    let big = "上游背景".repeat(1500);
    let runner = SeqRunner::new().text(a, "第一轮的话").text(w, "第二轮的话");
    set_graph(
        &store,
        &project.id,
        Graph {
            nodes: vec![
                node("t", NodeKind::InputText, json!({ "text": big })),
                node("g", NodeKind::GroupChat, json!({ "botIds": [a.id, w.id] })),
            ],
            edges: vec![edge(("t", "out"), ("g", "context"))],
        },
    );
    let mut exec = exec_for(&store, &project.id);
    exec.start(3_000, &runner).unwrap();
    let out = exec.state.runs["g"].output.clone().unwrap();
    assert_eq!(out["verdict"], "no_reviewer", "{out}");
    let w_prompt = &runner.calls_for(&w.id)[0];
    assert!(
        w_prompt.contains("第一轮的话"),
        "the newest turn must survive a long upstream context (prompt {} chars)",
        w_prompt.len()
    );
    assert!(w_prompt.contains("## 群聊记录"), "transcript section present");
    let i_tr = w_prompt.find("## 群聊记录").unwrap();
    let i_up = w_prompt.find("## 上游输入").unwrap();
    assert!(i_tr < i_up, "the transcript comes before the upstream context");
}

// ---------------------------------------------------------------------------
// rev67w11: simple group — allBots + role-driven lead / decider / reviewer
// ---------------------------------------------------------------------------

fn role_draft(name: &str, role: BotRole) -> BotDraft {
    BotDraft {
        role: Some(role),
        ..bot_draft(name)
    }
}

#[test]
fn group_chat_all_bots_puts_every_enabled_bot_in_the_room() {
    let (store, project, b) = setup("all-bots", &["策划", "写码", "验收"]);
    let (a, w, c) = (&b[0], &b[1], &b[2]);
    update_bot(
        &store,
        &w.id,
        BotPatch {
            enabled: Some(false),
            ..Default::default()
        },
        1_100,
    )
    .unwrap();
    // `botIds` is empty on purpose: `allBots` alone defines the member list
    let runner = SeqRunner::new().text(a, "方案").text(c, "验收");
    let exec = run_group(
        &store,
        &project,
        json!({ "allBots": true, "botIds": [] }),
        &runner,
    );
    let out = exec.state.runs["g"].output.clone().unwrap();
    assert_eq!(out["verdict"], "no_reviewer", "{out}");
    // setup() also creates the project placeholder bot (enabled) — it is in the room too,
    // while the disabled 写码 is not
    let all = list_bots(&store).unwrap();
    let placeholder = all.iter().find(|x| x.name == "占位成员").unwrap();
    assert_eq!(out["turns"].as_u64(), Some(3), "{out}");
    assert_eq!(
        runner.bot_order(),
        vec![a.id.clone(), c.id.clone(), placeholder.id.clone()],
        "allBots = every enabled bot, disabled ones are not dispatched"
    );
    // allBots with zero enabled bots is a config error, not an empty room
    update_bot(
        &store,
        &placeholder.id,
        BotPatch {
            enabled: Some(false),
            ..Default::default()
        },
        1_200,
    )
    .unwrap();
    update_bot(
        &store,
        &a.id,
        BotPatch {
            enabled: Some(false),
            ..Default::default()
        },
        1_200,
    )
    .unwrap();
    update_bot(
        &store,
        &c.id,
        BotPatch {
            enabled: Some(false),
            ..Default::default()
        },
        1_200,
    )
    .unwrap();
    set_graph(&store, &project.id, group_graph(json!({ "allBots": true })));
    let mut exec2 = exec_for(&store, &project.id);
    exec2.start(4_000, &SeqRunner::new()).unwrap();
    assert_eq!(exec2.state.runs["g"].state, NodeState::Failed);
    let err = exec2.state.runs["g"].error.clone().unwrap_or_default();
    assert!(err.contains("allBots is on but there is no enabled bot"), "{err}");
    assert_eq!(exec2.state.runs["g"].attempt, 1, "a config error is not retried");
}

#[test]
fn group_chat_role_defaults_pick_the_lead_and_the_reviewer() {
    let dir = temp_dir("role-defaults");
    let store = Store::new(&dir);
    // creation order = ring order: 写码(worker) → 主持(lead) → 验收(reviewer) → 裁判(judge)
    let w = create_bot(&store, bot_draft("写码"), 1_000).unwrap();
    let l = create_bot(&store, role_draft("主持", BotRole::Lead), 1_001).unwrap();
    let r = create_bot(&store, role_draft("验收", BotRole::Reviewer), 1_002).unwrap();
    let j = create_bot(&store, role_draft("裁判", BotRole::Judge), 1_003).unwrap();
    let project = create_project(&store, project_draft(&w.id), 2_000).unwrap();

    // lead mode + allBots, no leadBotId / reviewerBotId / reworkFrom in the config:
    // the Lead role starts the round, the Reviewer role closes it and gates with VERDICT
    let runner = SeqRunner::new()
        .text(&l, "先分工")
        .text(&j, "裁判意见")
        .text(&w, "写码")
        .text(&r, "VERDICT: PASS");
    let exec = run_group(
        &store,
        &project,
        json!({ "allBots": true, "mode": "lead" }),
        &runner,
    );
    let out = exec.state.runs["g"].output.clone().unwrap();
    assert_eq!(out["verdict"], "pass", "{out}");
    assert_eq!(out["turns"].as_u64(), Some(4), "{out}");
    assert_eq!(
        runner.bot_order(),
        vec![l.id.clone(), j.id.clone(), w.id.clone(), r.id.clone()],
        "the Lead role opens the round, the Reviewer role closes it"
    );
    let tr = out["transcript"].as_array().unwrap();
    assert_eq!(tr[3]["kind"], "review", "{out}");
    assert_eq!(tr[3]["botId"], r.id.as_str());

    // an explicit reviewerBotId still wins over the role: 写码 reviews, 验收 speaks as a worker
    let runner2 = SeqRunner::new()
        .text(&l, "方案")
        .text(&r, "验收意见")
        .text(&j, "裁判意见")
        .text(&w, "VERDICT: PASS");
    let exec2 = run_group(
        &store,
        &project,
        json!({ "allBots": true, "reviewerBotId": w.id }),
        &runner2,
    );
    let out2 = exec2.state.runs["g"].output.clone().unwrap();
    assert_eq!(out2["verdict"], "pass", "{out2}");
    let tr2 = out2["transcript"].as_array().unwrap();
    assert_eq!(tr2.last().unwrap()["botId"], w.id.as_str(), "{out2}");
    assert_eq!(tr2.last().unwrap()["kind"], "review", "{out2}");
    assert_eq!(runner2.bot_order().last(), Some(&w.id), "explicit reviewer speaks last");

    // auto mode without deciderBotId: the Judge role is the decider
    let runner3 = SeqRunner::new();
    let exec3 = run_group(
        &store,
        &project,
        json!({ "allBots": true, "mode": "auto", "maxTurns": 2 }),
        &runner3,
    );
    let _ = exec3;
    let judge_calls = runner3.calls_for(&j.id);
    assert_eq!(judge_calls.len(), 1, "the Judge role was asked to pick the next speaker");
    assert!(
        judge_calls[0].contains("群聊主持人") && judge_calls[0].contains("裁判"),
        "decider prompt: {}",
        judge_calls[0]
    );
}
