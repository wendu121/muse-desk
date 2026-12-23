//! Project CRUD + the default single-bot graph (DESIGN-bot-project.md §9 M1).
//!
//! Persistence layout is owned by `musedesk_core::store::Store`:
//! `<root>/projects/<projectId>/project.json` (+ tasks.jsonl / events.jsonl / artifacts/).

use musedesk_core::domain::{
    Bot, Edge, Graph, Node, NodeKind, PortRef, Project, ProjectEvent, ProjectStatus,
};
use musedesk_core::graph::{fnv1a64, validate};
use musedesk_core::store::Store;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// One budget window. Raised from 12 to 24 in P6: a `bot_pool` charges one dispatch per worker,
/// so a 10-bot pool + 4 nodes needs 13. A `Resume` after exhaustion grants another window anyway.
pub const DEFAULT_MAX_DISPATCHES: u32 = 24;

pub fn new_project_id(now_ms: i64) -> String {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("proj-{now_ms:x}-{n:x}")
}

/// Hash of the member role cards. Any change to a role card / output format / private memory
/// changes the salt, which changes every `cache_key` (so cached node outputs are invalidated).
pub fn role_salt(bots: &[Bot]) -> String {
    let items: Vec<(&str, &str, &str, &str)> = bots
        .iter()
        .map(|b| {
            (
                b.id.as_str(),
                b.role_card.as_str(),
                b.output_format.as_str(),
                b.private_memory.as_str(),
            )
        })
        .collect();
    let payload = serde_json::to_string(&items).unwrap_or_default();
    format!("{:016x}", fnv1a64(payload.as_bytes()))
}

/// `in(InputText) -> bot(BotChat) -> out(OutputFile)` — the M1 single-bot topology.
pub fn single_bot_graph(bot_id: &str, title: &str) -> Graph {
    Graph {
        nodes: vec![
            Node {
                id: "in".to_string(),
                kind: NodeKind::InputText,
                title: "任务输入".to_string(),
                // empty text -> the executor falls back to `project.brief`
                config: json!({ "text": "" }),
            },
            Node {
                id: "bot".to_string(),
                kind: NodeKind::BotChat,
                title: title.to_string(),
                config: json!({ "botId": bot_id }),
            },
            Node {
                id: "out".to_string(),
                kind: NodeKind::OutputFile,
                title: "产出".to_string(),
                config: json!({}),
            },
        ],
        edges: vec![
            Edge {
                from: PortRef { node: "in".to_string(), port: "out".to_string() },
                to: PortRef { node: "bot".to_string(), port: "task".to_string() },
            },
            Edge {
                from: PortRef { node: "bot".to_string(), port: "out".to_string() },
                to: PortRef { node: "out".to_string(), port: "content".to_string() },
            },
        ],
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectDraft {
    pub name: String,
    #[serde(default)]
    pub brief: String,
    #[serde(default)]
    pub goal: String,
    #[serde(default)]
    pub member_bot_ids: Vec<String>,
    /// When omitted, a single-bot graph is built from `member_bot_ids[0]`.
    #[serde(default)]
    pub graph: Option<Graph>,
    #[serde(default)]
    pub max_dispatches: Option<u32>,
    #[serde(default)]
    pub require_human_approval: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectPatch {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub brief: Option<String>,
    #[serde(default)]
    pub goal: Option<String>,
    #[serde(default)]
    pub member_bot_ids: Option<Vec<String>>,
    #[serde(default)]
    pub graph: Option<Graph>,
    #[serde(default)]
    pub max_dispatches: Option<u32>,
    #[serde(default)]
    pub require_human_approval: Option<bool>,
}

pub fn list_projects(store: &Store) -> Result<Vec<Project>, String> {
    let dir = store.root().join("projects");
    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e,
        Err(ref e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.to_string()),
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path().join("project.json");
        if !path.exists() {
            continue;
        }
        let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let project: Project = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        out.push(project);
    }
    out.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));
    Ok(out)
}

pub fn create_project(store: &Store, draft: ProjectDraft, now_ms: i64) -> Result<Project, String> {
    let name = draft.name.trim();
    if name.is_empty() {
        return Err("project.name is required".to_string());
    }
    let graph = match draft.graph {
        Some(g) => g,
        None => {
            let bot_id = draft
                .member_bot_ids
                .first()
                .cloned()
                .ok_or_else(|| "project needs a member bot (memberBotIds[0]) or an explicit graph".to_string())?;
            single_bot_graph(&bot_id, name)
        }
    };
    validate(&graph).map_err(|e| format!("invalid graph: {e}"))?;

    let project = Project {
        id: new_project_id(now_ms),
        name: name.to_string(),
        brief: draft.brief,
        goal: draft.goal,
        rolling_summary: String::new(),
        member_bot_ids: draft.member_bot_ids,
        graph,
        status: ProjectStatus::Idle,
        require_human_approval: draft.require_human_approval,
        max_dispatches: draft.max_dispatches.unwrap_or(DEFAULT_MAX_DISPATCHES),
        dispatches: 0,
        created_at: now_ms,
        updated_at: now_ms,
        completed_at: None,
    };
    store.save_project(&project).map_err(|e| e.to_string())?;
    Ok(project)
}

pub fn load_project(store: &Store, project_id: &str) -> Result<Project, String> {
    store.load_project(project_id).map_err(|e| e.to_string())
}

/// rev67w11: project ids are file names under `<root>/projects/`, so only the generated shape
/// (`proj-<hex>-<hex>`, plus `-` / `_` for hand-made fixtures) is accepted. Anything with a
/// separator, a drive letter or a `..` segment is refused before it can reach `remove_dir_all`.
pub fn safe_project_id(project_id: &str) -> bool {
    !project_id.is_empty()
        && project_id.len() <= 128
        && !project_id.starts_with('.')
        && project_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Deletes `<root>/projects/<id>/` — `project.json`, `state.json`, `events.jsonl`, `tasks.jsonl`,
/// `artifacts/` and the cancel flag. Returns `false` when the project does not exist (deleting a
/// project twice is not an error). The "is a run in flight?" check belongs to the command layer:
/// `musedesk-runtime` has no view of the Tauri running-guard set.
pub fn delete_project(store: &Store, project_id: &str) -> Result<bool, String> {
    if !safe_project_id(project_id) {
        return Err(format!("invalid project id: {project_id}"));
    }
    let dir = store.project_dir(project_id);
    if !dir.join("project.json").exists() {
        return Ok(false);
    }
    std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(true)
}

pub fn update_project(
    store: &Store,
    project_id: &str,
    patch: ProjectPatch,
    now_ms: i64,
) -> Result<Project, String> {
    let mut project = load_project(store, project_id)?;
    if let Some(name) = patch.name {
        if name.trim().is_empty() {
            return Err("project.name is required".to_string());
        }
        project.name = name.trim().to_string();
    }
    if let Some(brief) = patch.brief {
        project.brief = brief;
    }
    if let Some(goal) = patch.goal {
        project.goal = goal;
    }
    if let Some(members) = patch.member_bot_ids {
        project.member_bot_ids = members;
    }
    let mut graph_changed = false;
    if let Some(graph) = patch.graph {
        validate(&graph).map_err(|e| format!("invalid graph: {e}"))?;
        if graph != project.graph {
            project.graph = graph;
            graph_changed = true;
        }
    }
    if let Some(max) = patch.max_dispatches {
        project.max_dispatches = max;
    }
    if let Some(flag) = patch.require_human_approval {
        project.require_human_approval = flag;
    }
    project.updated_at = now_ms;
    if graph_changed {
        // The saved run state describes a graph that no longer exists. Drop it so the canvas
        // goes back to idle and `start` is available again (cache.json stays: cache keys are
        // content-addressed, so untouched nodes still hit on the next run).
        let state_path = store.project_dir(project_id).join("state.json");
        match std::fs::remove_file(&state_path) {
            Ok(()) => {}
            Err(ref e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
        project.status = ProjectStatus::Idle;
        project.dispatches = 0;
        project.completed_at = None;
        let seq = store
            .read_events(project_id)
            .map(|evs| evs.len() as u64)
            .unwrap_or(0)
            + 1;
        let ev = ProjectEvent {
            id: format!("ev-{}-{}", project.id, seq),
            project_id: project.id.clone(),
            ts: now_ms,
            kind: "project.graph_updated".to_string(),
            task_id: None,
            bot_id: None,
            text: Some(format!(
                "{} nodes / {} edges",
                project.graph.nodes.len(),
                project.graph.edges.len()
            )),
        };
        store.append_event(project_id, &ev).map_err(|e| e.to_string())?;
    }
    store.save_project(&project).map_err(|e| e.to_string())?;
    Ok(project)
}
