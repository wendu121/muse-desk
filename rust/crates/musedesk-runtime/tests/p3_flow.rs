//! P3: Bot / Project CRUD + graph executor wired to `musedesk_core::graph::reduce_graph`.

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
    let dir = std::env::temp_dir().join(format!("musedesk-p3-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn store_at(dir: &PathBuf) -> Store {
    Store::new(dir.clone())
}

struct FakeRunner {
    calls: RefCell<Vec<NodeRequest>>,
    reply: String,
    fail_first: usize,
    always_fail: bool,
}

impl FakeRunner {
    fn ok(reply: &str) -> Self {
        Self {
            calls: RefCell::new(Vec::new()),
            reply: reply.to_string(),
            fail_first: 0,
            always_fail: false,
        }
    }

    fn always_failing() -> Self {
        Self {
            always_fail: true,
            ..Self::ok("")
        }
    }

    fn call_count(&self) -> usize {
        self.calls.borrow().len()
    }
}

impl NodeRunner for FakeRunner {
    fn run(&self, req: &NodeRequest) -> Result<NodeOutput, String> {
        let n = self.calls.borrow().len();
        self.calls.borrow_mut().push(req.clone());
        if self.always_fail || n < self.fail_first {
            return Err(format!("boom #{n}"));
        }
        Ok(NodeOutput::reply(self.reply.clone()))
    }
}

fn bot_draft() -> BotDraft {
    BotDraft {
        account_id: "acc-1".into(),
        name: "主程".into(),
        role: Some(BotRole::Lead),
        role_card: "你是首席工程师，负责把任务拆小并交付。".into(),
        output_format: "Markdown，代码块标注语言".into(),
        private_memory: "记住：回复用中文".into(),
    }
}

fn project_draft(bot_id: &str, max_dispatches: Option<u32>) -> ProjectDraft {
    ProjectDraft {
        name: "M1 单兵任务".into(),
        brief: "为仓库写一个 README".into(),
        goal: "交付文档".into(),
        member_bot_ids: vec![bot_id.to_string()],
        graph: None,
        max_dispatches,
        require_human_approval: false,
    }
}

const REPLY: &str = "好的，README 已写好。\n\n## ARTIFACT\n- status: DONE\n- files: README.md, docs/plan.md\n";

fn event_kinds(store: &Store, project_id: &str) -> Vec<String> {
    store
        .read_events(project_id)
        .unwrap()
        .into_iter()
        .map(|e| e.kind)
        .collect()
}

fn count_of(kinds: &[String], kind: &str) -> usize {
    kinds.iter().filter(|k| *k == kind).count()
}

fn gate_graph() -> Graph {
    Graph {
        nodes: vec![
            Node {
                id: "in".into(),
                kind: NodeKind::InputText,
                title: "输入".into(),
                config: json!({ "text": "草稿内容" }),
            },
            Node {
                id: "gate".into(),
                kind: NodeKind::HumanGate,
                title: "人工确认".into(),
                config: json!({}),
            },
            Node {
                id: "out".into(),
                kind: NodeKind::OutputFile,
                title: "产出".into(),
                config: json!({}),
            },
        ],
        edges: vec![
            Edge {
                from: PortRef { node: "in".into(), port: "out".into() },
                to: PortRef { node: "gate".into(), port: "in".into() },
            },
            Edge {
                from: PortRef { node: "gate".into(), port: "out".into() },
                to: PortRef { node: "out".into(), port: "content".into() },
            },
        ],
    }
}

// ---------------------------------------------------------------------------
// Bot CRUD
// ---------------------------------------------------------------------------

#[test]
fn bot_crud_roundtrip() {
    let dir = temp_dir("bot-crud");
    let store = store_at(&dir);

    assert!(list_bots(&store).unwrap().is_empty());

    let bot = create_bot(&store, bot_draft(), 1_000).unwrap();
    assert!(bot.id.starts_with("bot-"));
    assert_eq!(bot.role, BotRole::Lead);
    assert!(bot.enabled);
    assert_eq!(bot.created_at, 1_000);

    let listed = list_bots(&store).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, bot.id);
    // persisted on disk as camelCase bots.json
    let raw = std::fs::read_to_string(store.bots_path()).unwrap();
    assert!(raw.contains("\"accountId\": \"acc-1\""));
    assert!(raw.contains("\"schemaVersion\": 1"));

    let updated = update_bot(
        &store,
        &bot.id,
        BotPatch {
            name: Some("架构师".into()),
            role: Some(BotRole::Reviewer),
            enabled: Some(false),
            ..Default::default()
        },
        2_000,
    )
    .unwrap();
    assert_eq!(updated.name, "架构师");
    assert_eq!(updated.role, BotRole::Reviewer);
    assert!(!updated.enabled);
    assert_eq!(updated.updated_at, 2_000);
    assert_eq!(updated.role_card, bot.role_card, "untouched fields survive the patch");

    // validation
    let err = create_bot(
        &store,
        BotDraft { name: "  ".into(), ..bot_draft() },
        3_000,
    )
    .unwrap_err();
    assert!(err.contains("bot.name is required"), "{err}");
    let err = create_bot(
        &store,
        BotDraft { account_id: String::new(), ..bot_draft() },
        3_000,
    )
    .unwrap_err();
    assert!(err.contains("bot.accountId is required"), "{err}");
    assert!(update_bot(&store, &bot.id, BotPatch { name: Some("".into()), ..Default::default() }, 3_000).is_err());
    assert!(update_bot(&store, "bot-missing", BotPatch::default(), 3_000).is_err());

    assert!(delete_bot(&store, &bot.id).unwrap());
    assert!(!delete_bot(&store, &bot.id).unwrap());
    assert!(list_bots(&store).unwrap().is_empty());
}

// ---------------------------------------------------------------------------
// Project CRUD
// ---------------------------------------------------------------------------

#[test]
fn project_crud_and_single_bot_graph() {
    let dir = temp_dir("project-crud");
    let store = store_at(&dir);
    let bot = create_bot(&store, bot_draft(), 1_000).unwrap();

    let project = create_project(&store, project_draft(&bot.id, None), 2_000).unwrap();
    assert!(project.id.starts_with("proj-"));
    assert_eq!(project.status, ProjectStatus::Idle);
    assert_eq!(project.max_dispatches, DEFAULT_MAX_DISPATCHES);
    assert_eq!(project.graph.nodes.len(), 3);
    assert_eq!(project.graph.edges.len(), 2);
    assert!(validate(&project.graph).is_ok());
    let bot_node = project.graph.nodes.iter().find(|n| n.id == "bot").unwrap();
    assert_eq!(bot_node.kind, NodeKind::BotChat);
    assert_eq!(bot_node.config["botId"], json!(bot.id));

    let listed = list_projects(&store).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, project.id);

    let loaded = load_project(&store, &project.id).unwrap();
    assert_eq!(loaded, project);

    let patched = update_project(
        &store,
        &project.id,
        ProjectPatch {
            brief: Some("新的 brief".into()),
            max_dispatches: Some(3),
            require_human_approval: Some(true),
            ..Default::default()
        },
        3_000,
    )
    .unwrap();
    assert_eq!(patched.brief, "新的 brief");
    assert_eq!(patched.max_dispatches, 3);
    assert!(patched.require_human_approval);
    assert_eq!(patched.updated_at, 3_000);
    assert_eq!(load_project(&store, &project.id).unwrap().brief, "新的 brief");

    // validation
    let err = create_project(&store, ProjectDraft { name: " ".into(), ..project_draft(&bot.id, None) }, 4_000)
        .unwrap_err();
    assert!(err.contains("project.name is required"), "{err}");
    let err = create_project(
        &store,
        ProjectDraft { member_bot_ids: vec![], ..project_draft(&bot.id, None) },
        4_000,
    )
    .unwrap_err();
    assert!(err.contains("member bot"), "{err}");

    // an invalid graph is rejected before anything is persisted
    let bad = Graph {
        nodes: vec![Node {
            id: "only".into(),
            kind: NodeKind::InputText,
            title: String::new(),
            config: json!({}),
        }],
        edges: vec![Edge {
            from: PortRef { node: "only".into(), port: "out".into() },
            to: PortRef { node: "only".into(), port: "out".into() },
        }],
    };
    let err = create_project(
        &store,
        ProjectDraft { graph: Some(bad.clone()), ..project_draft(&bot.id, None) },
        4_000,
    )
    .unwrap_err();
    assert!(err.contains("invalid graph"), "{err}");
    let err = update_project(
        &store,
        &project.id,
        ProjectPatch { graph: Some(bad), ..Default::default() },
        4_000,
    )
    .unwrap_err();
    assert!(err.contains("invalid graph"), "{err}");
    assert_eq!(list_projects(&store).unwrap().len(), 1);
    assert!(update_project(&store, "proj-missing", ProjectPatch::default(), 4_000).is_err());
}

#[test]
fn role_salt_tracks_role_cards() {
    let dir = temp_dir("salt");
    let store = store_at(&dir);
    let bot = create_bot(&store, bot_draft(), 1_000).unwrap();
    let bots = list_bots(&store).unwrap();
    let salt1 = role_salt(&bots);
    assert_eq!(salt1.len(), 16);

    update_bot(
        &store,
        &bot.id,
        BotPatch { role_card: Some("换了一张角色卡".into()), ..Default::default() },
        2_000,
    )
    .unwrap();
    let salt2 = role_salt(&list_bots(&store).unwrap());
    assert_ne!(salt1, salt2, "changing a role card must change the salt");

    // F10: private memory is part of the prompt, so it must be part of the salt too
    update_bot(
        &store,
        &bot.id,
        BotPatch { private_memory: Some("记住：回答尽量简短".into()), ..Default::default() },
        3_000,
    )
    .unwrap();
    let salt3 = role_salt(&list_bots(&store).unwrap());
    assert_ne!(salt2, salt3, "changing private memory must change the salt");
}

// ---------------------------------------------------------------------------
// Executor: single-bot flow
// ---------------------------------------------------------------------------

#[test]
fn executor_runs_single_bot_project_end_to_end() {
    let dir = temp_dir("exec-flow");
    let store = store_at(&dir);
    let bot = create_bot(&store, bot_draft(), 1_000).unwrap();
    let project = create_project(&store, project_draft(&bot.id, None), 2_000).unwrap();

    let mut exec = Executor::new(store_at(&dir), project.clone(), list_bots(&store).unwrap());
    let runner = FakeRunner::ok(REPLY);
    exec.start(10_000, &runner).unwrap();

    // runner was invoked once, for the BotChat node, with the assembled prompt
    assert_eq!(runner.call_count(), 1);
    let calls = runner.calls.borrow();
    let req = &calls[0];
    assert_eq!(req.node_id, "bot");
    assert_eq!(req.kind, NodeKind::BotChat);
    assert_eq!(req.bot_id.as_deref(), Some(bot.id.as_str()));
    assert_eq!(req.account_id.as_deref(), Some("acc-1"));
    assert_eq!(req.attempt, 1);
    let prompt = req.prompt.as_deref().unwrap();
    assert!(prompt.contains("# 你的角色\n你是首席工程师"), "{prompt}");
    assert!(prompt.contains("# 私有记忆\n记住：回复用中文"), "{prompt}");
    assert!(prompt.contains("# 项目背景\n为仓库写一个 README"), "{prompt}");
    assert!(prompt.contains("标题：M1 单兵任务"), "{prompt}");
    assert!(prompt.contains("说明：为仓库写一个 README"), "{prompt}");
    assert!(prompt.contains("## ARTIFACT"), "{prompt}");
    drop(calls);

    // final state
    assert!(exec.state.completed, "state: {:?}", exec.state);
    assert!(!exec.state.failed);
    assert_eq!(exec.state.dispatches, 3, "in + bot + out");
    for id in ["in", "bot", "out"] {
        assert_eq!(exec.state.runs[id].state, NodeState::Done, "node {id}");
    }
    assert_eq!(exec.state.runs["bot"].attempt, 1);
    let bot_out = exec.state.runs["bot"].output.clone().unwrap();
    assert_eq!(bot_out["status"], json!("done"));
    assert_eq!(bot_out["out"], json!("好的，README 已写好。"));
    assert_eq!(bot_out["files"], json!(["README.md", "docs/plan.md"]));
    assert_eq!(bot_out["raw"], json!(REPLY));

    // project persisted with derived status
    assert_eq!(exec.project.status, ProjectStatus::Completed);
    assert_eq!(exec.project.dispatches, 3);
    assert_eq!(exec.project.completed_at, Some(10_000));
    let saved = store.load_project(&project.id).unwrap();
    assert_eq!(saved.status, ProjectStatus::Completed);
    assert_eq!(saved.completed_at, Some(10_000));

    // artifacts: raw reply per BotChat attempt + final output file
    let artifacts = dir.join("projects").join(&project.id).join("artifacts");
    let bot_art = std::fs::read_to_string(artifacts.join("bot-1.md")).unwrap();
    assert_eq!(bot_art, REPLY);
    let out_art = std::fs::read_to_string(artifacts.join("out-1.md")).unwrap();
    assert_eq!(out_art, "好的，README 已写好。");

    // cache file written
    let cache: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(exec.cache_path()).unwrap()).unwrap();
    assert_eq!(cache.as_object().unwrap().len(), 3);

    // events
    let kinds = event_kinds(&store, &project.id);
    assert_eq!(count_of(&kinds, "project.started"), 1, "{kinds:?}");
    assert_eq!(count_of(&kinds, "node.dispatched"), 3, "{kinds:?}");
    assert_eq!(count_of(&kinds, "node.completed"), 3, "{kinds:?}");
    assert_eq!(count_of(&kinds, "node.artifact"), 2, "{kinds:?}");
    assert_eq!(count_of(&kinds, "project.completed"), 1, "{kinds:?}");
    assert_eq!(count_of(&kinds, "node.failed"), 0, "{kinds:?}");
    let events = store.read_events(&project.id).unwrap();
    let ids: Vec<&str> = events.iter().map(|e| e.id.as_str()).collect();
    assert!(ids.iter().all(|id| id.starts_with(&format!("ev-{}-", project.id))));
    assert!(events.windows(2).all(|w| w[0].id != w[1].id), "event ids unique");
    assert!(events.iter().any(|e| e.kind == "node.artifact"
        && e.text.as_deref().unwrap_or("").ends_with("out-1.md")));

    // F8: `node.dispatched` must be logged *before* the node runs, so the event log reads
    // dispatched -> artifact/completed instead of completed -> dispatched
    for id in ["in", "bot", "out"] {
        let pos = |kind: &str| {
            events
                .iter()
                .position(|e| e.kind == kind && e.task_id.as_deref() == Some(id))
                .unwrap_or_else(|| panic!("missing {kind} event for {id}"))
        };
        assert!(
            pos("node.dispatched") < pos("node.completed"),
            "{id}: node.dispatched must precede node.completed"
        );
    }

    assert!(exec.notifications.iter().any(|(lvl, msg)| lvl == "success" && msg == "project completed"));
}

#[test]
fn second_run_reuses_cache_and_skips_runner() {
    let dir = temp_dir("exec-cache");
    let store = store_at(&dir);
    let bot = create_bot(&store, bot_draft(), 1_000).unwrap();
    let project = create_project(&store, project_draft(&bot.id, None), 2_000).unwrap();

    let runner1 = FakeRunner::ok(REPLY);
    Executor::new(store_at(&dir), project.clone(), list_bots(&store).unwrap())
        .start(10_000, &runner1)
        .unwrap();
    assert_eq!(runner1.call_count(), 1);

    // fresh executor with an EMPTY graph state (state.json removed) but the same cache.json
    let _ = std::fs::remove_file(dir.join("projects").join(&project.id).join("state.json"));
    let mut exec2 = Executor::new(store_at(&dir), project.clone(), list_bots(&store).unwrap());
    let runner2 = FakeRunner::ok("不该被用到");
    exec2.start(20_000, &runner2).unwrap();

    assert_eq!(runner2.call_count(), 0, "cached nodes must not hit the runner");
    assert!(exec2.state.completed);
    let kinds = event_kinds(&store, &project.id);
    assert_eq!(count_of(&kinds, "node.cache_hit"), 3, "{kinds:?}");
    assert_eq!(count_of(&kinds, "node.cached"), 3, "{kinds:?}");
    assert_eq!(count_of(&kinds, "node.completed"), 3, "only the first run completed nodes");
    let out = exec2.state.runs["bot"].output.clone().unwrap();
    assert_eq!(out["out"], json!("好的，README 已写好。"));
    assert_eq!(exec2.state.dispatches, 3, "cache hits still consume dispatches");
}

#[test]
fn editing_a_role_card_invalidates_the_cache() {
    let dir = temp_dir("exec-salt");
    let store = store_at(&dir);
    let bot = create_bot(&store, bot_draft(), 1_000).unwrap();
    let project = create_project(&store, project_draft(&bot.id, None), 2_000).unwrap();

    let runner1 = FakeRunner::ok(REPLY);
    Executor::new(store_at(&dir), project.clone(), list_bots(&store).unwrap())
        .start(10_000, &runner1)
        .unwrap();

    update_bot(
        &store,
        &bot.id,
        BotPatch { role_card: Some("你是严格的安全审查员".into()), ..Default::default() },
        11_000,
    )
    .unwrap();

    let runner2 = FakeRunner::ok(REPLY);
    let mut exec2 = Executor::new(store_at(&dir), project.clone(), list_bots(&store).unwrap());
    exec2.start(20_000, &runner2).unwrap();
    assert_eq!(runner2.call_count(), 1, "role card change must bust the cache");
    assert!(runner2.calls.borrow()[0]
        .prompt
        .as_deref()
        .unwrap()
        .contains("你是严格的安全审查员"));
}

// ---------------------------------------------------------------------------
// Executor: retries / failure / budget
// ---------------------------------------------------------------------------

#[test]
fn runner_error_retries_then_succeeds() {
    let dir = temp_dir("exec-retry");
    let store = store_at(&dir);
    let bot = create_bot(&store, bot_draft(), 1_000).unwrap();
    let project = create_project(&store, project_draft(&bot.id, None), 2_000).unwrap();

    let mut exec = Executor::new(store_at(&dir), project.clone(), list_bots(&store).unwrap());
    let runner = FakeRunner {
        fail_first: 1,
        ..FakeRunner::ok(REPLY)
    };
    exec.start(10_000, &runner).unwrap();

    assert_eq!(runner.call_count(), 2, "one failure + one retry");
    assert_eq!(runner.calls.borrow()[1].attempt, 2);
    assert!(exec.state.completed);
    assert_eq!(exec.state.runs["bot"].attempt, 2);
    assert_eq!(exec.state.runs["bot"].state, NodeState::Done);
    assert_eq!(exec.state.dispatches, 4, "in + bot#1 + bot#2 + out");
    assert_eq!(exec.project.status, ProjectStatus::Completed);

    let kinds = event_kinds(&store, &project.id);
    assert_eq!(count_of(&kinds, "node.retrying"), 1, "{kinds:?}");
    assert_eq!(count_of(&kinds, "node.failed"), 0, "{kinds:?}");
    let events = store.read_events(&project.id).unwrap();
    let retry = events.iter().find(|e| e.kind == "node.retrying").unwrap();
    assert_eq!(retry.text.as_deref(), Some("boom #0"));
    assert_eq!(retry.task_id.as_deref(), Some("bot"));
}

#[test]
fn runner_always_failing_fails_the_project_and_skips_downstream() {
    let dir = temp_dir("exec-fail");
    let store = store_at(&dir);
    let bot = create_bot(&store, bot_draft(), 1_000).unwrap();
    let project = create_project(&store, project_draft(&bot.id, None), 2_000).unwrap();

    let mut exec = Executor::new(store_at(&dir), project.clone(), list_bots(&store).unwrap());
    let runner = FakeRunner::always_failing();
    exec.start(10_000, &runner).unwrap();

    assert_eq!(runner.call_count(), 2, "max_attempts defaults to 2");
    assert_eq!(exec.state.runs["bot"].state, NodeState::Failed);
    assert_eq!(exec.state.runs["bot"].error.as_deref(), Some("boom #1"));
    assert_eq!(exec.state.runs["out"].state, NodeState::Skipped);
    assert!(exec.state.failed);
    assert!(!exec.state.completed);
    assert_eq!(exec.project.status, ProjectStatus::Failed);

    let kinds = event_kinds(&store, &project.id);
    assert_eq!(count_of(&kinds, "node.failed"), 1, "{kinds:?}");
    assert_eq!(count_of(&kinds, "node.skipped"), 1, "{kinds:?}");
    assert_eq!(count_of(&kinds, "project.failed"), 1, "{kinds:?}");
    assert_eq!(count_of(&kinds, "project.completed"), 0, "{kinds:?}");
    assert!(exec.notifications.iter().any(|(lvl, _)| lvl == "error"));
}

#[test]
fn budget_exhaustion_pauses_before_the_next_dispatch() {
    let dir = temp_dir("exec-budget");
    let store = store_at(&dir);
    let bot = create_bot(&store, bot_draft(), 1_000).unwrap();
    let project = create_project(&store, project_draft(&bot.id, Some(2)), 2_000).unwrap();

    let mut exec = Executor::new(store_at(&dir), project.clone(), list_bots(&store).unwrap());
    let runner = FakeRunner::ok(REPLY);
    exec.start(10_000, &runner).unwrap();

    assert_eq!(runner.call_count(), 1, "in + bot fit in the budget, out does not");
    assert_eq!(exec.state.dispatches, 2);
    assert!(exec.state.paused);
    assert!(!exec.state.completed);
    assert_eq!(exec.state.runs["in"].state, NodeState::Done);
    assert_eq!(exec.state.runs["bot"].state, NodeState::Done);
    assert_eq!(exec.state.runs["out"].state, NodeState::Idle);
    assert_eq!(exec.project.status, ProjectStatus::Paused);

    let kinds = event_kinds(&store, &project.id);
    assert_eq!(count_of(&kinds, "project.budget_exhausted"), 1, "{kinds:?}");
    assert_eq!(count_of(&kinds, "project.completed"), 0, "{kinds:?}");
    assert!(exec
        .notifications
        .iter()
        .any(|(lvl, msg)| lvl == "error" && msg.contains("budget")));
}

#[test]
fn disabled_bot_fails_the_node_without_calling_the_runner() {
    let dir = temp_dir("exec-disabled");
    let store = store_at(&dir);
    let bot = create_bot(&store, bot_draft(), 1_000).unwrap();
    update_bot(&store, &bot.id, BotPatch { enabled: Some(false), ..Default::default() }, 1_500).unwrap();
    let project = create_project(&store, project_draft(&bot.id, None), 2_000).unwrap();

    let mut exec = Executor::new(store_at(&dir), project.clone(), list_bots(&store).unwrap());
    let runner = FakeRunner::ok(REPLY);
    exec.start(10_000, &runner).unwrap();

    assert_eq!(runner.call_count(), 0);
    assert_eq!(exec.state.runs["bot"].state, NodeState::Failed);
    assert!(exec.state.runs["bot"].error.as_deref().unwrap().contains("disabled"));
    assert_eq!(exec.project.status, ProjectStatus::Failed);
    // R3 (coverage): a disabled bot is a node-config error — no retry, no second dispatch
    assert_eq!(exec.state.runs["bot"].attempt, 1, "no retry attempt was started");
    assert_eq!(exec.state.dispatches, 2, "in + bot only; the retry was not charged");
    let kinds = event_kinds(&store, &project.id);
    assert_eq!(count_of(&kinds, "node.retrying"), 0, "{kinds:?}");
}

// ---------------------------------------------------------------------------
// Executor: human gate
// ---------------------------------------------------------------------------

#[test]
fn human_gate_waits_then_approve_releases_downstream() {
    let dir = temp_dir("exec-gate-ok");
    let store = store_at(&dir);
    let bot = create_bot(&store, bot_draft(), 1_000).unwrap();
    let project = create_project(
        &store,
        ProjectDraft { graph: Some(gate_graph()), ..project_draft(&bot.id, None) },
        2_000,
    )
    .unwrap();

    let mut exec = Executor::new(store_at(&dir), project.clone(), list_bots(&store).unwrap());
    let runner = FakeRunner::ok(REPLY);
    exec.start(10_000, &runner).unwrap();

    assert_eq!(exec.state.runs["gate"].state, NodeState::WaitingHuman);
    assert_eq!(exec.state.runs["out"].state, NodeState::Idle);
    assert_eq!(exec.project.status, ProjectStatus::Running);
    assert_eq!(runner.call_count(), 0);
    let kinds = event_kinds(&store, &project.id);
    assert_eq!(count_of(&kinds, "node.awaiting_human"), 1, "{kinds:?}");
    assert!(!dir.join("projects").join(&project.id).join("artifacts").join("out-1.md").exists());

    exec.human_decision("gate", true, None, 20_000, &runner).unwrap();

    assert_eq!(exec.state.runs["gate"].state, NodeState::Done);
    assert_eq!(exec.state.runs["out"].state, NodeState::Done);
    assert!(exec.state.completed);
    assert_eq!(exec.project.status, ProjectStatus::Completed);
    let art = std::fs::read_to_string(
        dir.join("projects").join(&project.id).join("artifacts").join("out-1.md"),
    )
    .unwrap();
    assert_eq!(art, "草稿内容");
    let kinds = event_kinds(&store, &project.id);
    assert_eq!(count_of(&kinds, "node.human_approved"), 1, "{kinds:?}");
    assert_eq!(count_of(&kinds, "project.completed"), 1, "{kinds:?}");
}

#[test]
fn human_gate_reject_fails_the_project() {
    let dir = temp_dir("exec-gate-no");
    let store = store_at(&dir);
    let bot = create_bot(&store, bot_draft(), 1_000).unwrap();
    let project = create_project(
        &store,
        ProjectDraft { graph: Some(gate_graph()), ..project_draft(&bot.id, None) },
        2_000,
    )
    .unwrap();

    let mut exec = Executor::new(store_at(&dir), project.clone(), list_bots(&store).unwrap());
    let runner = FakeRunner::ok(REPLY);
    exec.start(10_000, &runner).unwrap();
    exec.human_decision("gate", false, Some("不行，重写".into()), 20_000, &runner)
        .unwrap();

    assert_eq!(exec.state.runs["gate"].state, NodeState::Failed);
    assert_eq!(exec.state.runs["gate"].error.as_deref(), Some("不行，重写"));
    assert_eq!(exec.state.runs["out"].state, NodeState::Skipped);
    assert!(exec.state.failed);
    assert_eq!(exec.project.status, ProjectStatus::Failed);
    let events = store.read_events(&project.id).unwrap();
    let rej = events.iter().find(|e| e.kind == "node.human_rejected").unwrap();
    assert_eq!(rej.text.as_deref(), Some("不行，重写"));
    // deciding a node that is not waiting is a no-op
    exec.human_decision("gate", true, None, 21_000, &runner).unwrap();
    assert!(exec.state.failed);
}

#[test]
fn graph_state_survives_executor_restart() {
    let dir = temp_dir("exec-restart");
    let store = store_at(&dir);
    let bot = create_bot(&store, bot_draft(), 1_000).unwrap();
    let project = create_project(
        &store,
        ProjectDraft { graph: Some(gate_graph()), ..project_draft(&bot.id, None) },
        2_000,
    )
    .unwrap();
    let runner = FakeRunner::ok(REPLY);

    // 1st "command": start, stops at the human gate
    {
        let mut exec = Executor::new(store_at(&dir), project.clone(), list_bots(&store).unwrap());
        exec.start(10_000, &runner).unwrap();
        assert_eq!(exec.state.runs["gate"].state, NodeState::WaitingHuman);
        assert!(exec.state_path().exists());
    }

    // 2nd "command": a brand new Executor picks the persisted state back up
    {
        let fresh = load_project(&store, &project.id).unwrap();
        let mut exec = Executor::new(store_at(&dir), fresh, list_bots(&store).unwrap());
        assert_eq!(exec.state.runs["in"].state, NodeState::Done);
        assert_eq!(exec.state.runs["gate"].state, NodeState::WaitingHuman);
        assert_eq!(exec.state.dispatches, 1);
        exec.human_decision("gate", true, None, 20_000, &runner).unwrap();
        assert!(exec.state.completed);
        assert_eq!(exec.project.status, ProjectStatus::Completed);
    }

    // 3rd "command": start on an already started project is a no-op, runner stays untouched
    {
        let fresh = load_project(&store, &project.id).unwrap();
        assert_eq!(fresh.status, ProjectStatus::Completed);
        assert_eq!(fresh.completed_at, Some(20_000));
        let mut exec = Executor::new(store_at(&dir), fresh, list_bots(&store).unwrap());
        exec.start(30_000, &runner).unwrap();
        assert_eq!(runner.call_count(), 0);
        assert!(exec.state.completed);
        assert_eq!(exec.project.completed_at, Some(20_000), "completion time is not overwritten");
        assert_eq!(exec.state.dispatches, 2, "in + out; the human gate decision is not a dispatch");
    }

    // a changed role salt discards the persisted state (fresh runs, cache still keyed by salt)
    update_bot(&store, &bot.id, BotPatch { role_card: Some("新角色卡".into()), ..Default::default() }, 40_000)
        .unwrap();
    let fresh = load_project(&store, &project.id).unwrap();
    let exec = Executor::new(store_at(&dir), fresh, list_bots(&store).unwrap());
    assert!(!exec.state.started);
    assert_eq!(exec.state.runs["in"].state, NodeState::Idle);
}

#[test]
fn delete_project_removes_the_directory_and_refuses_bad_ids() {
    let dir = temp_dir("delete-project");
    let store = store_at(&dir);
    let bot = create_bot(
        &store,
        BotDraft {
            account_id: "acc-1".into(),
            name: "写码".into(),
            role: Some(BotRole::Worker),
            ..Default::default()
        },
        1_000,
    )
    .unwrap();
    let keep = create_project(&store, project_draft(&bot.id, None), 2_000).unwrap();
    let gone = create_project(&store, project_draft(&bot.id, None), 2_001).unwrap();
    // give the doomed project some state + an artifact so the whole tree is exercised
    let runner = FakeRunner::ok("好的\n\n## ARTIFACT\n- status: DONE\n- files: -\n");
    let mut exec = Executor::new(store.clone(), load_project(&store, &gone.id).unwrap(), list_bots(&store).unwrap());
    exec.start(3_000, &runner).unwrap();
    assert!(store.project_dir(&gone.id).join("state.json").exists());
    let art_dir = store.project_dir(&gone.id).join("artifacts");
    assert!(
        std::fs::read_dir(&art_dir).map(|d| d.count() > 0).unwrap_or(false),
        "the doomed project wrote at least one artifact"
    );

    assert!(delete_project(&store, &gone.id).unwrap());
    assert!(!store.project_dir(&gone.id).exists(), "the whole project dir is gone");
    let left: Vec<String> = list_projects(&store).unwrap().into_iter().map(|p| p.id).collect();
    assert_eq!(left, vec![keep.id.clone()], "only the deleted project disappeared");
    assert!(load_project(&store, &keep.id).is_ok(), "the other project still loads");
    assert!(!delete_project(&store, &gone.id).unwrap(), "deleting twice returns false");
    assert!(delete_project(&store, "../..").unwrap_err().contains("invalid project id"));
    assert!(delete_project(&store, "").unwrap_err().contains("invalid project id"));
    assert!(delete_project(&store, "proj-1/../../x").unwrap_err().contains("invalid project id"));
    assert!(store.root().join("projects").exists(), "a refused id never touches the tree");
}
