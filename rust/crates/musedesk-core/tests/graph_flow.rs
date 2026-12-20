use musedesk_core::catalog::*;
use musedesk_core::contract::{parse_output_contract, ContractStatus};
use musedesk_core::domain::*;
use musedesk_core::graph::*;
use musedesk_core::pool::*;
use musedesk_core::prompt::*;
use musedesk_core::store::Store;
use serde_json::{json, Value};

fn node(id: &str, kind: NodeKind) -> Node {
    Node {
        id: id.into(),
        kind,
        title: id.into(),
        config: Value::Null,
    }
}

fn edge(from: (&str, &str), to: (&str, &str)) -> Edge {
    Edge {
        from: PortRef {
            node: from.0.into(),
            port: from.1.into(),
        },
        to: PortRef {
            node: to.0.into(),
            port: to.1.into(),
        },
    }
}

fn linear_graph() -> Graph {
    Graph {
        nodes: vec![
            node("n1", NodeKind::InputText),
            node("n2", NodeKind::BotChat),
            node("n3", NodeKind::OutputFile),
        ],
        edges: vec![
            edge(("n1", "out"), ("n2", "task")),
            edge(("n2", "out"), ("n3", "content")),
        ],
    }
}

fn run_node_ids(cmds: &[Command]) -> Vec<String> {
    cmds.iter()
        .filter_map(|c| match c {
            Command::RunNode { node_id, .. } => Some(node_id.clone()),
            _ => None,
        })
        .collect()
}

fn event_kinds(cmds: &[Command]) -> Vec<String> {
    cmds.iter()
        .filter_map(|c| match c {
            Command::EmitEvent { kind, .. } => Some(kind.clone()),
            _ => None,
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Graph reducer
// ---------------------------------------------------------------------------

#[test]
fn linear_graph_runs_to_completion() {
    let g = linear_graph();
    validate(&g).unwrap();
    assert_eq!(topo_order(&g).unwrap(), vec!["n1", "n2", "n3"]);

    let st0 = GraphState::new("p1", &g, 12, "salt");

    // Start -> only the source node is dispatched
    let (st1, cmds) = reduce_graph(&g, &st0, &GraphInput::Start { now: 1 });
    assert_eq!(run_node_ids(&cmds), vec!["n1"]);
    assert_eq!(st1.runs["n1"].state, NodeState::Running);
    assert_eq!(st1.runs["n2"].state, NodeState::Idle);
    assert!(st1.started);

    // n1 done -> n2 dispatched with resolved input
    let (st2, cmds) = reduce_graph(
        &g,
        &st1,
        &GraphInput::NodeCompleted {
            node_id: "n1".into(),
            output: json!({ "out": "写一版首页文案" }),
            now: 2,
        },
    );
    assert_eq!(run_node_ids(&cmds), vec!["n2"]);
    assert_eq!(st2.runs["n2"].inputs["task"], json!("写一版首页文案"));

    // n2 done -> n3 dispatched with bot reply
    let (st3, cmds) = reduce_graph(
        &g,
        &st2,
        &GraphInput::NodeCompleted {
            node_id: "n2".into(),
            output: json!({ "out": "正文内容" }),
            now: 3,
        },
    );
    assert_eq!(run_node_ids(&cmds), vec!["n3"]);
    assert_eq!(st3.runs["n3"].inputs["content"], json!("正文内容"));
    assert!(!st3.completed);

    // n3 done -> project completed
    let (st4, cmds) = reduce_graph(
        &g,
        &st3,
        &GraphInput::NodeCompleted {
            node_id: "n3".into(),
            output: json!({}),
            now: 4,
        },
    );
    assert!(st4.completed);
    assert!(!st4.failed);
    assert!(event_kinds(&cmds).contains(&"project.completed".to_string()));
}

#[test]
fn start_is_idempotent() {
    let g = linear_graph();
    let st0 = GraphState::new("p1", &g, 12, "salt");
    let (st1, _) = reduce_graph(&g, &st0, &GraphInput::Start { now: 1 });
    let (st2, cmds) = reduce_graph(&g, &st1, &GraphInput::Start { now: 2 });
    assert!(cmds.is_empty());
    assert_eq!(st1, st2);
}

#[test]
fn cached_node_skips_execution() {
    let g = linear_graph();
    let st0 = GraphState::new("p1", &g, 12, "salt");
    let (st1, _) = reduce_graph(&g, &st0, &GraphInput::Start { now: 1 });
    let (st2, cmds) = reduce_graph(
        &g,
        &st1,
        &GraphInput::NodeCached {
            node_id: "n1".into(),
            output: json!({ "out": "cached" }),
            now: 2,
        },
    );
    assert_eq!(st2.runs["n1"].state, NodeState::Done);
    assert_eq!(run_node_ids(&cmds), vec!["n2"]);
    assert!(event_kinds(&cmds).contains(&"node.cached".to_string()));
}

#[test]
fn failure_retries_then_skips_downstream() {
    let g = linear_graph();
    let st0 = GraphState::new("p1", &g, 12, "salt");
    let (st1, _) = reduce_graph(&g, &st0, &GraphInput::Start { now: 1 });

    // first failure -> retry with attempt = 2
    let (st2, cmds) = reduce_graph(
        &g,
        &st1,
        &GraphInput::NodeFailed {
            node_id: "n1".into(),
            error: "timeout".into(),
            retryable: true,
            now: 2,
        },
    );
    assert_eq!(run_node_ids(&cmds), vec!["n1"]);
    assert_eq!(st2.runs["n1"].attempt, 2);
    assert_eq!(st2.runs["n1"].state, NodeState::Running);
    assert!(event_kinds(&cmds).contains(&"node.retrying".to_string()));

    // second failure -> terminal, downstream skipped, project failed
    let (st3, cmds) = reduce_graph(
        &g,
        &st2,
        &GraphInput::NodeFailed {
            node_id: "n1".into(),
            error: "timeout".into(),
            retryable: true,
            now: 3,
        },
    );
    assert_eq!(st3.runs["n1"].state, NodeState::Failed);
    assert_eq!(st3.runs["n2"].state, NodeState::Skipped);
    assert_eq!(st3.runs["n3"].state, NodeState::Skipped);
    assert!(st3.failed);
    assert!(event_kinds(&cmds).contains(&"project.failed".to_string()));
}

/// R3: a deterministic failure (`retryable: false`, e.g. a bad node config) fails the node on the
/// first attempt — no `node.retrying`, no extra dispatch — and skips downstream exactly like a
/// terminal retryable failure.
#[test]
fn non_retryable_failure_fails_immediately_without_a_retry_dispatch() {
    let g = linear_graph();
    let st0 = GraphState::new("p1", &g, 12, "salt");
    let (st1, _) = reduce_graph(&g, &st0, &GraphInput::Start { now: 1 });
    let dispatches_before = st1.dispatches;

    let (st2, cmds) = reduce_graph(
        &g,
        &st1,
        &GraphInput::NodeFailed {
            node_id: "n1".into(),
            error: "bad config".into(),
            retryable: false,
            now: 2,
        },
    );
    assert_eq!(st2.runs["n1"].state, NodeState::Failed);
    assert_eq!(st2.runs["n1"].attempt, 1, "no retry attempt was started");
    assert_eq!(st2.runs["n1"].error.as_deref(), Some("bad config"));
    assert_eq!(st2.dispatches, dispatches_before, "no retry dispatch was charged");
    assert!(!event_kinds(&cmds).contains(&"node.retrying".to_string()), "{cmds:?}");
    assert!(event_kinds(&cmds).contains(&"node.failed".to_string()));
    assert_eq!(st2.runs["n2"].state, NodeState::Skipped);
    assert!(st2.failed);
}

#[test]
fn human_gate_blocks_until_approved() {
    let g = Graph {
        nodes: vec![
            node("n1", NodeKind::InputText),
            node("n2", NodeKind::HumanGate),
            node("n3", NodeKind::OutputFile),
        ],
        edges: vec![
            edge(("n1", "out"), ("n2", "in")),
            edge(("n2", "out"), ("n3", "content")),
        ],
    };
    validate(&g).unwrap();
    let st0 = GraphState::new("p1", &g, 12, "salt");
    let (st1, _) = reduce_graph(&g, &st0, &GraphInput::Start { now: 1 });
    let (st2, cmds) = reduce_graph(
        &g,
        &st1,
        &GraphInput::NodeCompleted {
            node_id: "n1".into(),
            output: json!({ "out": "draft" }),
            now: 2,
        },
    );
    assert_eq!(st2.runs["n2"].state, NodeState::WaitingHuman);
    assert!(cmds
        .iter()
        .any(|c| matches!(c, Command::AwaitHuman { node_id } if node_id == "n2")));
    assert_eq!(run_node_ids(&cmds), Vec::<String>::new());

    // approve -> gate becomes Done and downstream dispatches
    let (st3, cmds) = reduce_graph(
        &g,
        &st2,
        &GraphInput::HumanDecision {
            node_id: "n2".into(),
            approve: true,
            note: None,
            now: 3,
        },
    );
    assert_eq!(st3.runs["n2"].state, NodeState::Done);
    assert_eq!(run_node_ids(&cmds), vec!["n3"]);
    assert_eq!(st3.runs["n3"].inputs["content"], json!("draft"));
}

#[test]
fn human_gate_reject_fails_project() {
    let g = Graph {
        nodes: vec![
            node("n1", NodeKind::InputText),
            node("n2", NodeKind::HumanGate),
        ],
        edges: vec![edge(("n1", "out"), ("n2", "in"))],
    };
    let st0 = GraphState::new("p1", &g, 12, "salt");
    let (st1, _) = reduce_graph(&g, &st0, &GraphInput::Start { now: 1 });
    let (st2, _) = reduce_graph(
        &g,
        &st1,
        &GraphInput::NodeCompleted {
            node_id: "n1".into(),
            output: json!({ "out": "draft" }),
            now: 2,
        },
    );
    let (st3, cmds) = reduce_graph(
        &g,
        &st2,
        &GraphInput::HumanDecision {
            node_id: "n2".into(),
            approve: false,
            note: Some("不行".into()),
            now: 3,
        },
    );
    assert_eq!(st3.runs["n2"].state, NodeState::Failed);
    assert!(st3.failed);
    assert!(event_kinds(&cmds).contains(&"node.human_rejected".to_string()));
}

#[test]
fn budget_exhaustion_pauses_project() {
    let g = linear_graph();
    let st0 = GraphState::new("p1", &g, 1, "salt"); // only one dispatch allowed
    let (st1, _) = reduce_graph(&g, &st0, &GraphInput::Start { now: 1 });
    let (st2, cmds) = reduce_graph(
        &g,
        &st1,
        &GraphInput::NodeCompleted {
            node_id: "n1".into(),
            output: json!({ "out": "x" }),
            now: 2,
        },
    );
    assert!(st2.paused);
    assert!(run_node_ids(&cmds).is_empty());
    assert!(event_kinds(&cmds).contains(&"project.budget_exhausted".to_string()));
}

#[test]
fn resume_after_budget_exhaustion_grants_another_window() {
    let g = linear_graph();
    let st0 = GraphState::new("p1", &g, 1, "salt");
    let (st1, _) = reduce_graph(&g, &st0, &GraphInput::Start { now: 1 });
    // n1 dispatched (1/1) -> n2 hits the cap -> paused
    let (st2, _) = reduce_graph(
        &g,
        &st1,
        &GraphInput::NodeCompleted {
            node_id: "n1".into(),
            output: json!({ "out": "x" }),
            now: 2,
        },
    );
    assert!(st2.paused);
    assert_eq!(st2.max_dispatches, 1);

    // an explicit resume must actually let the project move: one more window of the same size
    let (st3, cmds) = reduce_graph(&g, &st2, &GraphInput::Resume { now: 3 });
    assert!(!st3.paused);
    assert_eq!(st3.max_dispatches, 2, "dispatches(1) + window(1)");
    assert_eq!(st3.budget_window, 1, "the window size itself does not grow");
    assert!(event_kinds(&cmds).contains(&"project.budget_extended".to_string()));
    assert_eq!(run_node_ids(&cmds), vec!["n2"], "the resumed project dispatches the blocked node");

    // resume while the cap is not reached leaves the budget alone
    let wide = GraphState::new("p1", &g, 5, "salt");
    let (w1, _) = reduce_graph(&g, &wide, &GraphInput::Start { now: 1 });
    let (w2, _) = reduce_graph(&g, &w1, &GraphInput::Pause { now: 2 });
    let (w3, cmds3) = reduce_graph(&g, &w2, &GraphInput::Resume { now: 3 });
    assert_eq!(w3.max_dispatches, 5);
    assert!(!event_kinds(&cmds3).contains(&"project.budget_extended".to_string()));
}

#[test]
fn branch_skips_untaken_port() {
    // n1 -> branch.if ; branch.true -> n3(output), branch.false -> n4(output)
    let g = Graph {
        nodes: vec![
            node("n1", NodeKind::InputText),
            node("n2", NodeKind::BranchIf),
            node("n3", NodeKind::OutputFile),
            node("n4", NodeKind::OutputFile),
        ],
        edges: vec![
            edge(("n1", "out"), ("n2", "in")),
            edge(("n2", "true"), ("n3", "content")),
            edge(("n2", "false"), ("n4", "content")),
        ],
    };
    validate(&g).unwrap();
    let st0 = GraphState::new("p1", &g, 12, "salt");
    let (st1, _) = reduce_graph(&g, &st0, &GraphInput::Start { now: 1 });
    let (st2, _) = reduce_graph(
        &g,
        &st1,
        &GraphInput::NodeCompleted {
            node_id: "n1".into(),
            output: json!({ "out": "ok" }),
            now: 2,
        },
    );
    // branch evaluated: only "true" port present
    let (st3, cmds) = reduce_graph(
        &g,
        &st2,
        &GraphInput::NodeCompleted {
            node_id: "n2".into(),
            output: json!({ "true": "go" }),
            now: 3,
        },
    );
    assert_eq!(run_node_ids(&cmds), vec!["n3"]);
    assert_eq!(st3.runs["n4"].state, NodeState::Skipped);
}

#[test]
fn skipped_branch_sink_still_completes_the_project() {
    let g = Graph {
        nodes: vec![
            node("n1", NodeKind::InputText),
            node("n2", NodeKind::BranchIf),
            node("n3", NodeKind::OutputFile),
            node("n4", NodeKind::OutputFile),
        ],
        edges: vec![
            edge(("n1", "out"), ("n2", "in")),
            edge(("n2", "true"), ("n3", "content")),
            edge(("n2", "false"), ("n4", "content")),
        ],
    };
    let st0 = GraphState::new("p1", &g, 12, "salt");
    let (st1, _) = reduce_graph(&g, &st0, &GraphInput::Start { now: 1 });
    let (st2, _) = reduce_graph(
        &g,
        &st1,
        &GraphInput::NodeCompleted {
            node_id: "n1".into(),
            output: json!({ "out": "ok" }),
            now: 2,
        },
    );
    let (st3, cmds) = reduce_graph(
        &g,
        &st2,
        &GraphInput::NodeCompleted {
            node_id: "n2".into(),
            output: json!({ "true": "go" }),
            now: 3,
        },
    );
    assert_eq!(run_node_ids(&cmds), vec!["n3"]);
    assert!(!st3.completed, "n3 is still running");
    // n3 done -> n4 stays Skipped -> every sink is settled -> project completes
    let (st4, cmds) = reduce_graph(
        &g,
        &st3,
        &GraphInput::NodeCompleted {
            node_id: "n3".into(),
            output: json!({}),
            now: 4,
        },
    );
    assert_eq!(st4.runs["n4"].state, NodeState::Skipped);
    assert!(st4.completed, "a skipped sink must not keep the project running forever");
    assert!(event_kinds(&cmds).contains(&"project.completed".to_string()));
}

#[test]
fn fanout_input_charges_extra_dispatches_to_the_budget() {
    let g = linear_graph();
    let st0 = GraphState::new("p1", &g, 12, "salt");
    let (st1, cmds) = reduce_graph(
        &g,
        &st0,
        &GraphInput::Fanout {
            node_id: "n2".into(),
            extra: 2,
            now: 7,
        },
    );
    assert_eq!(st1.dispatches, 2);
    assert_eq!(st1.updated_at, 7);
    assert!(cmds.is_empty());
    // extra 0 is a no-op (single-worker pool)
    let (st2, _) = reduce_graph(
        &g,
        &st1,
        &GraphInput::Fanout {
            node_id: "n2".into(),
            extra: 0,
            now: 8,
        },
    );
    assert_eq!(st2.dispatches, 2);
    assert_eq!(st2.updated_at, 7);
}

#[test]
fn validation_rejects_cycles_and_bad_ports() {
    // cycle between two bot nodes
    let cyclic = Graph {
        nodes: vec![node("a", NodeKind::BotChat), node("b", NodeKind::BotChat)],
        edges: vec![edge(("a", "out"), ("b", "task")), edge(("b", "out"), ("a", "task"))],
    };
    assert_eq!(validate(&cyclic), Err(GraphError::Cycle));

    // text port into a json port (`input_file.out` is `text` since P7.1; a file cannot feed
    // `merge.candidates` directly — go through `transform`)
    let mismatched = Graph {
        nodes: vec![node("a", NodeKind::InputFile), node("b", NodeKind::MergeConcat)],
        edges: vec![edge(("a", "out"), ("b", "candidates"))],
    };
    assert!(matches!(validate(&mismatched), Err(GraphError::PortTypeMismatch { .. })));

    // unknown port
    let bad_port = Graph {
        nodes: vec![node("a", NodeKind::InputText), node("b", NodeKind::BotChat)],
        edges: vec![edge(("a", "nope"), ("b", "task"))],
    };
    assert!(matches!(validate(&bad_port), Err(GraphError::UnknownPort { .. })));

    // wrong direction
    let wrong_dir = Graph {
        nodes: vec![node("a", NodeKind::InputText), node("b", NodeKind::BotChat)],
        edges: vec![edge(("b", "task"), ("a", "out"))],
    };
    assert!(matches!(
        validate(&wrong_dir),
        Err(GraphError::WrongPortDirection { .. })
    ));

    assert_eq!(validate(&Graph::default()), Err(GraphError::EmptyGraph));
}

#[test]
fn cache_key_changes_with_inputs_config_and_role_salt() {
    let n = node("n2", NodeKind::BotChat);
    let mut inputs = std::collections::BTreeMap::new();
    inputs.insert("task".to_string(), json!("a"));
    let k1 = cache_key(&n, &inputs, "salt");
    assert_eq!(k1, cache_key(&n, &inputs, "salt"));
    assert_ne!(k1, cache_key(&n, &inputs, "other-salt"));
    let mut inputs2 = inputs.clone();
    inputs2.insert("task".to_string(), json!("b"));
    assert_ne!(k1, cache_key(&n, &inputs2, "salt"));
    let mut n2 = n.clone();
    n2.config = json!({ "prompt": "x" });
    assert_ne!(k1, cache_key(&n2, &inputs, "salt"));
}

// ---------------------------------------------------------------------------
// Pool routing
// ---------------------------------------------------------------------------

#[test]
fn pool_prefers_ready_matching_worker() {
    let now = 1_000_000i64;
    let mut a = WorkerProfile::new("bot_a", "acct_a");
    a.strengths = vec!["code".into()];
    a.tasks_done = 9;
    a.tasks_failed = 1;

    let mut b = WorkerProfile::new("bot_b", "acct_b");
    b.tasks_done = 1;
    b.tasks_failed = 9;

    let mut c = WorkerProfile::new("bot_c", "acct_c");
    c.cooldown_until = Some(now + 60_000);

    let cfg = PoolConfig {
        require_strength: Some("code".into()),
        fanout: 2,
        ..Default::default()
    };
    let picked = pick_workers(&[a, b, c], &cfg, now);
    assert_eq!(picked[0], "bot_a");
    assert_eq!(picked.len(), 2);
    assert!(!picked.contains(&"bot_c".to_string()));
}

#[test]
fn pool_affinity_is_sticky_and_never_falls_back() {
    let now = 1_000_000i64;
    let mut a = WorkerProfile::new("bot_a", "acct_a");
    a.session_key = Some("thread-1".into());
    let b = WorkerProfile::new("bot_b", "acct_b");

    let sticky = PoolConfig {
        affinity_key: Some("thread-1".into()),
        ..Default::default()
    };
    assert_eq!(
        pick_worker(&[a.clone(), b.clone()], &sticky, now),
        Some("bot_a".to_string())
    );

    // affinity thread's worker is gone -> must not silently switch to another account
    let missing = PoolConfig {
        affinity_key: Some("thread-x".into()),
        ..Default::default()
    };
    assert_eq!(pick_worker(&[a, b], &missing, now), None);
}

#[test]
fn pool_excludes_auth_expired_and_disabled() {
    let now = 1_000_000i64;
    let mut a = WorkerProfile::new("bot_a", "acct_a");
    a.auth_expired = true;
    let mut b = WorkerProfile::new("bot_b", "acct_b");
    b.enabled = false;
    let cfg = PoolConfig::default();
    assert!(pick_workers(&[a, b], &cfg, now).is_empty());
}

#[test]
fn outcome_updates_profile_and_breaker_trips() {
    let now = 1_000_000i64;
    let mut w = WorkerProfile::new("b", "a");
    record_outcome(&mut w, true, 30_000, now);
    assert_eq!(w.tasks_done, 1);
    assert_eq!(w.avg_latency_ms, 30_000);
    record_outcome(&mut w, true, 60_000, now + 1);
    assert_eq!(w.avg_latency_ms, 36_000); // (30k*4 + 60k) / 5
    assert_eq!(w.last_used_at, now + 1);

    assert_eq!(trip_breaker(&mut w, 2, now, 60_000), None);
    assert_eq!(trip_breaker(&mut w, 3, now, 60_000), Some(now + 60_000));
    assert!(!w.is_ready(now));
    assert!(w.is_ready(now + 60_001));
}

// ---------------------------------------------------------------------------
// Output contract
// ---------------------------------------------------------------------------

#[test]
fn parses_output_contract_block() {
    let text = "正文内容\n\n## ARTIFACT\n- status: DONE\n- files: src/a.ts, src/b.ts\n```diff\n@@ -1 +1 @@\n-old\n+new\n```\n";
    let c = parse_output_contract(text);
    assert_eq!(c.status, ContractStatus::Done);
    assert_eq!(c.files, vec!["src/a.ts", "src/b.ts"]);
    assert!(c.diff.as_deref().unwrap().contains("+new"));
    assert_eq!(c.body, "正文内容");
}

#[test]
fn parses_needs_input_and_blocked() {
    let c = parse_output_contract("x\n## ARTIFACT\n- status: NEEDS_INPUT\n- files: -\n");
    assert_eq!(c.status, ContractStatus::NeedsInput);
    assert!(c.files.is_empty());
    assert!(c.diff.is_none());

    let c = parse_output_contract("x\n## ARTIFACT\n- status: BLOCKED\n");
    assert_eq!(c.status, ContractStatus::Blocked);
}

#[test]
fn missing_contract_is_unknown() {
    let c = parse_output_contract("just text");
    assert_eq!(c.status, ContractStatus::Unknown);
    assert_eq!(c.body, "just text");
    assert!(c.files.is_empty());
    assert!(c.diff.is_none());
}

#[test]
fn parses_rendered_contract_without_markdown_markers() {
    // What muse.ai's DOM yields (innerText): `<h2>ARTIFACT</h2>` + `<ul><li>status: DONE</li>`
    // lose their `## ` and `- ` prefixes, so the block arrives as a bare ARTIFACT line.
    let text = "PONG-P89\n\nARTIFACT\nstatus: DONE\nfiles: -";
    let c = parse_output_contract(text);
    assert_eq!(c.status, ContractStatus::Done);
    assert_eq!(c.body, "PONG-P89");
    assert!(c.files.is_empty());
    assert!(c.diff.is_none());
    assert_eq!(c.raw, text);

    let c = parse_output_contract("done\n\nartifact\n- status: NEEDS_INPUT\n- files: a.md, b.md");
    assert_eq!(c.status, ContractStatus::NeedsInput);
    assert_eq!(c.body, "done");
    assert_eq!(c.files, vec!["a.md", "b.md"]);
}

#[test]
fn bare_artifact_heading_without_contract_fields_is_not_a_marker() {
    // A rendered body heading "ARTIFACT" with no status:/files: below it is just prose.
    let c = parse_output_contract("intro\n\nARTIFACT\n\nthat is all");
    assert_eq!(c.status, ContractStatus::Unknown);
    assert_eq!(c.body, "intro\n\nARTIFACT\n\nthat is all");
}

#[test]
fn last_bare_artifact_with_fields_wins() {
    let text = "intro\n\nARTIFACT\n\nsection prose\n\nARTIFACT\nstatus: DONE\nfiles: a.md";
    let c = parse_output_contract(text);
    assert_eq!(c.status, ContractStatus::Done);
    assert_eq!(c.body, "intro\n\nARTIFACT\n\nsection prose");
    assert_eq!(c.files, vec!["a.md"]);
}

#[test]
fn crlf_rendered_contract_parses() {
    let c = parse_output_contract("PONG-CRLF\r\n\r\nARTIFACT\r\nstatus: DONE\r\nfiles: -\r\n");
    assert_eq!(c.status, ContractStatus::Done);
    assert_eq!(c.body, "PONG-CRLF");
    assert!(c.files.is_empty());
}

#[test]
fn bare_artifact_inside_a_sentence_is_not_a_marker() {
    let c = parse_output_contract("see ARTIFACT for details\nand more");
    assert_eq!(c.status, ContractStatus::Unknown);
    assert_eq!(c.body, "see ARTIFACT for details\nand more");
}

#[test]
fn real_marker_wins_over_a_bare_artifact_line_in_the_body() {
    let text = "half\nARTIFACT\nlater body\n## ARTIFACT\n- status: BLOCKED\n";
    let c = parse_output_contract(text);
    assert_eq!(c.status, ContractStatus::Blocked);
    assert_eq!(c.body, "half\nARTIFACT\nlater body");
}

// ---------------------------------------------------------------------------
// Prompt assembly
// ---------------------------------------------------------------------------

#[test]
fn prompt_includes_sections_and_truncates() {
    let long = "字".repeat(5000);
    let arts = vec![long];
    let p = assemble_prompt(&PromptCtx {
        role_card: "你是架构师",
        output_format: "",
        private_memory: "偏好 TypeScript",
        brief: "官网改版",
        rolling_summary: "已完成 T1",
        artifacts: &arts,
        task_title: "写文案",
        task_brief: "写首页文案",
    });
    assert!(p.contains("你是架构师"));
    assert!(p.contains("偏好 TypeScript"));
    assert!(p.contains("官网改版"));
    assert!(p.contains("已完成 T1"));
    assert!(p.contains("写文案"));
    assert!(p.contains("## ARTIFACT"));
    assert!(p.contains("(truncated)"));
    // 4000 artifact chars + overhead, far below the raw 5000-char artifact
    assert!(p.chars().count() < 5000 + 800);
}

// ---------------------------------------------------------------------------
// Store
// ---------------------------------------------------------------------------

#[test]
fn store_roundtrip() {
    let dir = std::env::temp_dir().join(format!("musedesk-core-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = Store::new(&dir);

    let bot = Bot {
        id: "b1".into(),
        account_id: "a1".into(),
        name: "阿墨".into(),
        role: BotRole::Lead,
        role_card: "你是架构师".into(),
        output_format: String::new(),
        private_memory: String::new(),
        enabled: true,
        created_at: 1,
        updated_at: 1,
    };
    store.save_bots(&[bot.clone()]).unwrap();
    assert_eq!(store.load_bots().unwrap(), vec![bot]);

    let ev = ProjectEvent {
        id: "e1".into(),
        project_id: "p1".into(),
        ts: 1,
        kind: "node.completed".into(),
        task_id: None,
        bot_id: None,
        text: None,
    };
    store.append_event("p1", &ev).unwrap();
    store.append_event("p1", &ev).unwrap();
    assert_eq!(store.read_events("p1").unwrap().len(), 2);

    let path = store.write_artifact("p1", "t1", 1, "hello").unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "hello");

    // F7: node ids / tags come from the graph JSON — a traversal attempt must stay inside
    // `artifacts/` (before the fix `../..` in a node id wrote outside the project dir)
    let artifacts = store.project_dir("p1").join("artifacts");
    let evil = store.write_artifact("p1", "../../evil", 1, "x").unwrap();
    assert_eq!(evil.parent().unwrap(), artifacts.as_path(), "{evil:?}");
    assert!(!evil.to_string_lossy().contains(".."), "{evil:?}");
    let evil_tag = store.write_artifact_tagged("p1", "t1", "../../a/b", 1, "x").unwrap();
    assert_eq!(evil_tag.parent().unwrap(), artifacts.as_path(), "{evil_tag:?}");
    assert!(!evil_tag.to_string_lossy().contains(".."), "{evil_tag:?}");
    let empty = store.write_artifact("p1", "", 1, "x").unwrap();
    assert_eq!(empty.parent().unwrap(), artifacts.as_path(), "{empty:?}");

    // R7: two raw ids that sanitise to the same string must not collide on disk; a clean id keeps
    // its plain file name (no hash suffix)
    let slash = store.write_artifact_tagged("p1", "t1", "a/b", 1, "x").unwrap();
    let under = store.write_artifact_tagged("p1", "t1", "a_b", 1, "x").unwrap();
    assert_ne!(slash, under, "a/b and a_b must not overwrite each other");
    assert_eq!(under.file_name().unwrap(), "t1-a_b-1.md", "clean ids keep their plain name");
    let slash_name = slash.file_name().unwrap().to_string_lossy().to_string();
    assert!(
        slash_name.starts_with("t1-a_b-") && slash_name.ends_with("-1.md") && slash_name != "t1-a_b-1.md",
        "sanitised ids get a short hash suffix: {slash:?}"
    );
    // deterministic: the same raw id always maps to the same file name
    let again = store.write_artifact_tagged("p1", "t1", "a/b", 1, "x").unwrap();
    assert_eq!(slash, again);
    // R10: an empty id must not collide with a literal `_` id
    let empty_name = store.write_artifact("p1", "", 1, "x").unwrap();
    let underscore = store.write_artifact("p1", "_", 1, "x").unwrap();
    assert_ne!(empty_name, underscore, "empty id vs literal `_`");
    assert_eq!(underscore.file_name().unwrap(), "_-1.md", "a clean `_` id keeps its plain name");
    // P7: the suffix is the full 64-bit FNV-1a (16 hex chars), not a truncated 32-bit one
    let hash_part = slash_name
        .trim_end_matches("-1.md")
        .trim_start_matches("t1-a_b-")
        .to_string();
    assert_eq!(hash_part.len(), 16, "full 64-bit hash suffix: {slash_name}");
    assert!(
        hash_part.chars().all(|c| c.is_ascii_hexdigit()),
        "hash suffix is hex: {slash_name}"
    );
    let empty_file = empty_name.file_name().unwrap().to_string_lossy().to_string();
    assert_eq!(empty_file.len(), 1 + 16 + 5, "_<16hex>-1.md: {empty_file}");
    assert!(
        empty_file.starts_with('_')
            && empty_file.ends_with("-1.md")
            && empty_file[1..17].chars().all(|c| c.is_ascii_hexdigit()),
        "empty id hashes to _<16hex>: {empty_file}"
    );

    store.write_summary("p1", "- 完成 T1").unwrap();
    let summary = std::fs::read_to_string(store.project_dir("p1").join("summary.md")).unwrap();
    assert_eq!(summary, "- 完成 T1");

    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// Node catalog (P5 canvas editor)
// ---------------------------------------------------------------------------

#[test]
fn catalog_covers_every_kind_and_mirrors_ports() {
    let cat = node_catalog();
    assert_eq!(cat.len(), NodeKind::ALL.len());
    assert_eq!(cat.len(), 17);

    let mut seen = std::collections::BTreeSet::new();
    for info in &cat {
        assert!(seen.insert(info.kind.clone()), "duplicate kind {}", info.kind);
        // the catalog's `kind` string is the wire name (serde round-trip)
        let parsed: NodeKind = serde_json::from_value(json!(info.kind)).unwrap();
        assert_eq!(parsed.as_str(), info.kind);
        let (ins, outs) = node_ports(parsed);
        let got_in: Vec<(String, String)> = info
            .inputs
            .iter()
            .map(|p| (p.name.clone(), p.ty.clone()))
            .collect();
        let want_in: Vec<(String, String)> = ins
            .iter()
            .map(|(n, t)| ((*n).to_string(), t.as_str().to_string()))
            .collect();
        assert_eq!(got_in, want_in, "inputs of {}", info.kind);
        let got_out: Vec<(String, String)> = info
            .outputs
            .iter()
            .map(|p| (p.name.clone(), p.ty.clone()))
            .collect();
        let want_out: Vec<(String, String)> = outs
            .iter()
            .map(|(n, t)| ((*n).to_string(), t.as_str().to_string()))
            .collect();
        assert_eq!(got_out, want_out, "outputs of {}", info.kind);
        assert_eq!(info.executable, is_executable(parsed), "executable of {}", info.kind);
        assert!(info.default_config.is_object(), "defaultConfig of {}", info.kind);
        assert!(!info.label.is_empty());
    }

    // P7: every kind in the palette now has an execution path (17 of 17; P8.35 added group_chat, P8.36 the two video kinds)
    let exec: Vec<&str> = cat
        .iter()
        .filter(|c| c.executable)
        .map(|c| c.kind.as_str())
        .collect();
    assert_eq!(
        exec,
        vec![
            "input_text",
            "input_file",
            "bot_chat",
            "bot_pool",
            "group_chat",
            "video_generate",
            "video_compose",
            "merge_concat",
            "merge_vote",
            "merge_judge",
            "branch_if",
            "loop_map",
            "human_gate",
            "transform",
            "output_file",
            "trigger_schedule",
            "subgraph"
        ]
    );
    // nothing is left marked "执行器未支持"
    let inert: Vec<&str> = cat
        .iter()
        .filter(|c| !c.executable)
        .map(|c| c.kind.as_str())
        .collect();
    assert!(inert.is_empty(), "{inert:?}");

    let bot = cat.iter().find(|c| c.kind == "bot_chat").unwrap();
    assert_eq!(bot.label, "Bot 对话");
    assert_eq!(bot.default_config, json!({ "botId": "" }));
    let out = cat.iter().find(|c| c.kind == "output_file").unwrap();
    assert!(out.outputs.is_empty());
    assert_eq!(out.inputs, vec![PortInfo { name: "content".into(), ty: "any".into() }]);
}

/// R3: `NodeFailed.retryable` defaults to `true` for payloads written before the field existed
/// (old `GraphInput` JSON keeps its retry semantics), and an explicit `false` survives a
/// serde round-trip.
#[test]
fn node_failed_retryable_defaults_to_true_for_old_payloads() {
    let old: GraphInput =
        serde_json::from_str(r#"{"kind":"node_failed","node_id":"n1","error":"boom","now":7}"#)
            .unwrap();
    assert_eq!(
        old,
        GraphInput::NodeFailed {
            node_id: "n1".into(),
            error: "boom".into(),
            retryable: true,
            now: 7,
        }
    );
    let explicit: GraphInput = serde_json::from_str(
        r#"{"kind":"node_failed","node_id":"n1","error":"bad config","retryable":false,"now":8}"#,
    )
    .unwrap();
    assert_eq!(
        explicit,
        GraphInput::NodeFailed {
            node_id: "n1".into(),
            error: "bad config".into(),
            retryable: false,
            now: 8,
        }
    );
    let json = serde_json::to_string(&explicit).unwrap();
    assert!(json.contains(r#""retryable":false"#), "{json}");
    let back: GraphInput = serde_json::from_str(&json).unwrap();
    assert_eq!(back, explicit, "an explicit retryable:false survives a round-trip");
}

/// P7.1: `input_file.out` is a `text` port. It used to be the only `File` port, and `validate`
/// only lets `Any` inputs accept a mismatched type — so a file node could reach
/// `output_file.content` / `human_gate.in` / `subgraph.in` but never `bot_chat.task` or
/// `transform.in`. `Text` is what the executor actually emits (`{ out: <text>, path, bytes }`).
#[test]
fn input_file_out_is_text_and_feeds_bot_chat_and_transform() {
    let g = Graph {
        nodes: vec![
            node("src", NodeKind::InputFile),
            node("bot", NodeKind::BotChat),
            node("x", NodeKind::Transform),
            node("out", NodeKind::OutputFile),
        ],
        edges: vec![
            edge(("src", "out"), ("bot", "task")),
            edge(("src", "out"), ("x", "in")),
            edge(("bot", "out"), ("out", "content")),
        ],
    };
    validate(&g).unwrap();
    assert_eq!(
        port_type(
            &g,
            &PortRef {
                node: "src".into(),
                port: "out".into()
            }
        ),
        Some(PortType::Text)
    );

    // `json` inputs still reject a text source: a file cannot be wired into `merge.candidates`
    // or `loop_map.list` directly (go through `transform`).
    let bad = Graph {
        nodes: vec![node("src", NodeKind::InputFile), node("m", NodeKind::MergeConcat)],
        edges: vec![edge(("src", "out"), ("m", "candidates"))],
    };
    assert!(
        matches!(validate(&bad), Err(GraphError::PortTypeMismatch { .. })),
        "{:?}",
        validate(&bad)
    );

    // no `file` port type is left anywhere in the palette
    let tys: Vec<String> = node_catalog()
        .iter()
        .flat_map(|c| c.inputs.iter().chain(c.outputs.iter()))
        .map(|p| p.ty.clone())
        .collect();
    assert!(!tys.iter().any(|t| t == "file"), "{tys:?}");
}

// ---------------------------------------------------------------------------
// Cancel: stop the run
// ---------------------------------------------------------------------------

#[test]
fn cancel_stops_every_unsettled_node_and_is_terminal() {
    let g = linear_graph();
    let st0 = GraphState::new("p1", &g, 12, "salt");
    let (st1, _) = reduce_graph(&g, &st0, &GraphInput::Start { now: 1 });
    assert_eq!(st1.runs["n1"].state, NodeState::Running);

    let (st2, cmds) = reduce_graph(&g, &st1, &GraphInput::Cancel { now: 2 });
    assert!(st2.cancelled && !st2.paused && !st2.completed && !st2.failed);
    assert_eq!(st2.runs["n1"].state, NodeState::Cancelled);
    assert_eq!(st2.runs["n2"].state, NodeState::Cancelled);
    assert_eq!(st2.runs["n3"].state, NodeState::Cancelled);
    assert_eq!(st2.runs["n1"].finished_at, Some(2));
    assert_eq!(event_kinds(&cmds), vec!["project.cancelled"]);
    assert!(run_node_ids(&cmds).is_empty());
    assert!(
        cmds.iter().any(|c| matches!(c, Command::Notify { level, message } if level == "info" && message.contains("cancelled"))),
        "{cmds:?}"
    );

    // a late completion for a cancelled node is dropped (it is not Running any more)
    let (st3, cmds) = reduce_graph(
        &g,
        &st2,
        &GraphInput::NodeCompleted {
            node_id: "n1".into(),
            output: json!({ "out": "too late" }),
            now: 3,
        },
    );
    assert_eq!(st3.runs["n1"].state, NodeState::Cancelled);
    assert!(st3.runs["n1"].output.is_none());
    assert!(cmds.is_empty(), "{cmds:?}");
    assert!(!st3.completed && st3.cancelled);

    // terminal: start / resume / pause / a second cancel change nothing and dispatch nothing
    for input in [
        GraphInput::Start { now: 4 },
        GraphInput::Resume { now: 5 },
        GraphInput::Pause { now: 6 },
        GraphInput::Cancel { now: 7 },
    ] {
        let (st, cmds) = reduce_graph(&g, &st3, &input);
        assert!(st.cancelled && !st.completed && !st.paused, "{input:?}");
        assert!(cmds.is_empty(), "{input:?} -> {cmds:?}");
        assert_eq!(st.runs["n1"].state, NodeState::Cancelled);
        assert_eq!(st.runs["n2"].state, NodeState::Cancelled);
    }
}

#[test]
fn cancel_also_stops_a_paused_or_waiting_project() {
    // paused mid-run
    let g = linear_graph();
    let st0 = GraphState::new("p1", &g, 12, "salt");
    let (st1, _) = reduce_graph(&g, &st0, &GraphInput::Start { now: 1 });
    let (st2, _) = reduce_graph(&g, &st1, &GraphInput::Pause { now: 2 });
    assert!(st2.paused);
    let (st3, cmds) = reduce_graph(&g, &st2, &GraphInput::Cancel { now: 3 });
    assert!(st3.cancelled && !st3.paused);
    assert_eq!(event_kinds(&cmds), vec!["project.cancelled"]);
    assert_eq!(st3.runs["n1"].state, NodeState::Cancelled);

    // waiting on a human gate
    let g2 = Graph {
        nodes: vec![node("h", NodeKind::HumanGate), node("out", NodeKind::OutputFile)],
        edges: vec![edge(("h", "out"), ("out", "content"))],
    };
    let s0 = GraphState::new("p2", &g2, 12, "salt");
    let (s1, cmds) = reduce_graph(&g2, &s0, &GraphInput::Start { now: 1 });
    assert_eq!(s1.runs["h"].state, NodeState::WaitingHuman);
    assert!(cmds.iter().any(|c| matches!(c, Command::AwaitHuman { .. })), "{cmds:?}");
    let (s2, _) = reduce_graph(&g2, &s1, &GraphInput::Cancel { now: 2 });
    assert_eq!(s2.runs["h"].state, NodeState::Cancelled);
    assert_eq!(s2.runs["out"].state, NodeState::Cancelled);
    assert!(s2.cancelled);
    // a human decision arriving after the cancel is ignored
    let (s3, cmds) = reduce_graph(
        &g2,
        &s2,
        &GraphInput::HumanDecision {
            node_id: "h".into(),
            approve: true,
            note: None,
            now: 3,
        },
    );
    assert_eq!(s3.runs["h"].state, NodeState::Cancelled);
    assert!(cmds.is_empty(), "{cmds:?}");
    assert!(!s3.completed);
}

#[test]
fn cancel_does_not_rewrite_a_finished_project() {
    let g = linear_graph();
    let st0 = GraphState::new("p1", &g, 12, "salt");
    let (st1, _) = reduce_graph(&g, &st0, &GraphInput::Start { now: 1 });
    let (st2, _) = reduce_graph(
        &g,
        &st1,
        &GraphInput::NodeCompleted { node_id: "n1".into(), output: json!({ "out": "a" }), now: 2 },
    );
    let (st3, _) = reduce_graph(
        &g,
        &st2,
        &GraphInput::NodeCompleted { node_id: "n2".into(), output: json!({ "out": "b" }), now: 3 },
    );
    let (st4, _) = reduce_graph(
        &g,
        &st3,
        &GraphInput::NodeCompleted { node_id: "n3".into(), output: json!({}), now: 4 },
    );
    assert!(st4.completed);
    let (st5, cmds) = reduce_graph(&g, &st4, &GraphInput::Cancel { now: 5 });
    assert!(st5.completed && !st5.cancelled);
    assert!(cmds.is_empty(), "{cmds:?}");
    assert_eq!(st5.runs["n3"].state, NodeState::Done);
}
