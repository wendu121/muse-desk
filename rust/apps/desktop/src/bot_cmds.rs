//! P3 command layer: Bot / Project CRUD + graph execution driven by the account webviews.
//!
//! Persistence root is `<appData>/workspace` (`bots.json`, `projects/<id>/…`), separate from
//! `accounts.json` so the existing account book stays untouched.
//!
//! `project_start` / `project_resume` / `project_human_decision` build a fresh `Executor` from
//! disk (state.json is reloaded by `Executor::new`), run it inside `spawn_blocking` with the
//! `WebviewRunner`, then report the resulting project + graph state back to the frontend.

use crate::theater_cmds::{
    activate_window, eval_value, inject_message, open_new_side_chat, wait_for_composer, NO_RELOAD_URL,
};
use crate::{lock_err, now_ms, AppState};
use musedesk_core::domain::{Bot, Project, ProjectEvent};
use musedesk_core::graph::GraphState;
use musedesk_core::store::Store;
use musedesk_runtime::bots::{
    create_bot as bots_create, delete_bot as bots_delete, list_bots as bots_list,
    update_bot as bots_update, BotDraft, BotPatch,
};
use musedesk_runtime::executor::{Executor, NodeOutput, NodeRequest, NodeRunner};
use musedesk_runtime::handoff::{
    SIDE_CHAT_COMPOSER_TIMEOUT_MS, SIDE_CHAT_SETTLE_MS,
};
use musedesk_runtime::projects::{
    create_project as proj_create, delete_project as proj_delete, list_projects as proj_list,
    load_project as proj_load, update_project as proj_update, ProjectDraft, ProjectPatch,
};
use musedesk_runtime::site::is_muse_host;
use musedesk_runtime::theater::extract_last_reply_script;
use musedesk_runtime::video::{VideoAction, VideoError, VideoReply, VideoSubmit};
use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};

fn workspace(state: &AppState) -> Store {
    Store::new(state.app_data_dir.join("workspace"))
}

/// Project ids whose executor step is in flight right now. A `project_start` on a `bot_pool`
/// blocks for minutes (one webview turn per worker), so `project_cancel` must not build a second
/// `Executor` and write `state.json` underneath it — when the id is in here, `project_cancel` only
/// drops `cancel.flag` and the running executor applies the cancel at its next checkpoint.
fn running_projects() -> &'static Mutex<HashSet<String>> {
    static RUNNING: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    RUNNING.get_or_init(|| Mutex::new(HashSet::new()))
}

fn is_running(project_id: &str) -> bool {
    let set = running_projects()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    set.contains(project_id)
}

/// Returned by `run_project_step` when another step is already in flight for the same project.
/// `project_cancel` matches on this exact string to fall back to the "flag only" path — keep the
/// wording in step with `project_cancel` if it ever changes.
const STEP_BUSY: &str = "项目正在运行：等当前步骤结束后再试";

struct RunningGuard(String);

impl RunningGuard {
    /// Atomically registers `project_id` as busy; `None` when a step is already in flight for it.
    ///
    /// A second `Executor` built from the same `state.json` would run the graph a second time
    /// underneath the first one: `chain` has no cross-process lock, so both write `state.json`,
    /// `events.jsonl` and `artifacts/` and both dispatch the same webview accounts. That is what
    /// `pause` followed by `resume` during a `bot_pool` step used to do (4 webview turns for a
    /// 2-worker pool, duplicated `project.completed`). `project_cancel` already avoided building
    /// a second executor by checking `is_running`; every other step now goes through this guard.
    fn try_enter(project_id: &str) -> Option<Self> {
        let mut set = running_projects()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !set.insert(project_id.to_string()) {
            return None;
        }
        Some(Self(project_id.to_string()))
    }
}

impl Drop for RunningGuard {
    fn drop(&mut self) {
        let mut set = running_projects()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        set.remove(&self.0);
    }
}

// ---------------------------------------------------------------------------
// Bot CRUD
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn list_bots(state: State<'_, AppState>) -> Result<Vec<Bot>, String> {
    bots_list(&workspace(&state))
}

#[tauri::command]
pub fn create_bot(state: State<'_, AppState>, draft: BotDraft) -> Result<Bot, String> {
    bots_create(&workspace(&state), draft, now_ms())
}

#[tauri::command]
pub fn update_bot(
    state: State<'_, AppState>,
    id: String,
    patch: BotPatch,
) -> Result<Bot, String> {
    bots_update(&workspace(&state), &id, patch, now_ms())
}

#[tauri::command]
pub fn delete_bot(state: State<'_, AppState>, id: String) -> Result<bool, String> {
    bots_delete(&workspace(&state), &id)
}

// ---------------------------------------------------------------------------
// Project CRUD
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn list_projects(state: State<'_, AppState>) -> Result<Vec<Project>, String> {
    proj_list(&workspace(&state))
}

#[tauri::command]
pub fn create_project(state: State<'_, AppState>, draft: ProjectDraft) -> Result<Project, String> {
    proj_create(&workspace(&state), draft, now_ms())
}

#[tauri::command]
pub fn update_project(
    state: State<'_, AppState>,
    id: String,
    patch: ProjectPatch,
) -> Result<Project, String> {
    proj_update(&workspace(&state), &id, patch, now_ms())
}

#[tauri::command]
pub fn get_project(state: State<'_, AppState>, id: String) -> Result<Project, String> {
    proj_load(&workspace(&state), &id)
}

/// rev67w11: deletes a project (`projects/<id>/` — project.json, state.json, events, artifacts).
/// Refuses while an executor step is in flight for that project: the step would keep writing
/// into the directory being removed. Cancel first, then delete.
#[tauri::command]
pub fn delete_project(state: State<'_, AppState>, id: String) -> Result<bool, String> {
    delete_project_checked(&workspace(&state), &id)
}

/// The guard split out of the command so it is unit-testable without a Tauri `AppState`.
fn delete_project_checked(store: &Store, project_id: &str) -> Result<bool, String> {
    if is_running(project_id) {
        return Err("项目正在运行：先点「取消」，等这一步停下来再删除".to_string());
    }
    proj_delete(store, project_id)
}

/// Palette metadata for the canvas editor: every node kind with its ports, default config
/// and whether the executor handles it today (single source of truth = `musedesk_core::catalog`).
#[tauri::command]
pub fn graph_catalog() -> Vec<musedesk_core::catalog::NodeKindInfo> {
    musedesk_core::catalog::node_catalog()
}

#[tauri::command]
pub fn project_events(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<Vec<ProjectEvent>, String> {
    workspace(&state)
        .read_events(&project_id)
        .map_err(|e| e.to_string())
}

/// The last persisted graph state, or `None` if the project has never been started.
#[tauri::command]
pub fn project_graph_state(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<Option<GraphState>, String> {
    let path = workspace(&state)
        .project_dir(&project_id)
        .join("state.json");
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|e| e.to_string()),
        Err(_) => Ok(None),
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactInfo {
    pub name: String,
    pub bytes: u64,
    pub modified_ms: i64,
}

fn artifacts_dir(state: &AppState, project_id: &str) -> std::path::PathBuf {
    workspace(state)
        .project_dir(project_id)
        .join("artifacts")
}

/// Lists `projects/<id>/artifacts/*.md`, newest first.
#[tauri::command]
pub fn project_artifacts(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<Vec<ArtifactInfo>, String> {
    let dir = artifacts_dir(&state, &project_id);
    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e,
        Err(ref e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.to_string()),
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let meta = match entry.metadata() {
            Ok(m) if m.is_file() => m,
            _ => continue,
        };
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        out.push(ArtifactInfo {
            name: entry.file_name().to_string_lossy().to_string(),
            bytes: meta.len(),
            modified_ms,
        });
    }
    out.sort_by(|a, b| b.modified_ms.cmp(&a.modified_ms).then(a.name.cmp(&b.name)));
    Ok(out)
}

/// Reads one artifact file by bare file name (no path separators, no `..`).
#[tauri::command]
pub fn project_artifact_text(
    state: State<'_, AppState>,
    project_id: String,
    name: String,
) -> Result<String, String> {
    if name.is_empty()
        || name.contains('/')
        || name.contains('\\')
        || name.contains("..")
        || name.contains(':')
    {
        return Err(format!("invalid artifact name: {name}"));
    }
    let path = artifacts_dir(&state, &project_id).join(&name);
    let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    // keep the UI responsive on huge replies
    const MAX_CHARS: usize = 200_000;
    if text.chars().count() > MAX_CHARS {
        Ok(format!(
            "{}\n…(truncated at {MAX_CHARS} chars)",
            text.chars().take(MAX_CHARS).collect::<String>()
        ))
    } else {
        Ok(text)
    }
}

// ---------------------------------------------------------------------------
// P8.36: binary artifacts for the <video> preview (P8.39: > 8 MB via the asset protocol)
// ---------------------------------------------------------------------------

/// Artifacts up to this size come back inline as base64 (Blob URL); anything bigger is returned
/// as an absolute `assetPath` that the page loads through the Tauri asset protocol
/// (`app.security.assetProtocol.scope` in `tauri.conf.json` — one directory wildcard per project).
const MAX_MEDIA_BYTES: u64 = 8 * 1024 * 1024;

/// P8.39: shape of the `project_artifact_media` reply. Up to `MAX_MEDIA_BYTES` the bytes travel in
/// `base64` (`bytes` = what was read); above it only `assetPath` is present, so a 12.8 MB clip is
/// never read into memory or pushed through the IPC bridge. Kept free of Tauri state so the
/// boundary is unit-testable.
fn media_reply(name: &str, path: &std::path::Path, len: u64) -> Result<serde_json::Value, String> {
    let mime = musedesk_runtime::video::artifact_mime(name);
    if len > MAX_MEDIA_BYTES {
        return Ok(serde_json::json!({
            "name": name,
            "mime": mime,
            "bytes": len,
            "assetPath": path.to_string_lossy(),
        }));
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    Ok(serde_json::json!({
        "name": name,
        "mime": mime,
        "bytes": bytes.len(),
        "base64": musedesk_runtime::video::b64_encode(&bytes),
    }))
}

/// One binary artifact (mp4 / webm / mov / m4a) for the `<video>` preview: base64 up to
/// `MAX_MEDIA_BYTES`, otherwise an `assetPath` for `convertFileSrc` (P8.39 — the old hard cap used
/// to refuse the 12.8 MB live clip with an `alert`).
#[tauri::command]
pub fn project_artifact_media(
    state: State<'_, AppState>,
    project_id: String,
    name: String,
) -> Result<serde_json::Value, String> {
    let store = workspace(&state);
    let path = store
        .artifact_path(&project_id, &name)
        .ok_or_else(|| format!("artifact not found: {name}"))?;
    let len = std::fs::metadata(&path).map_err(|e| e.to_string())?.len();
    media_reply(&name, &path, len)
}

// ---------------------------------------------------------------------------
// Webview runner: drives one BotChat node through the bound account's webview
// ---------------------------------------------------------------------------

/// How often the last assistant reply is re-read while waiting for the bot to answer.
const REPLY_POLL_MS: u64 = 1_500;
/// The streaming flag is sampled every tick, the reply only every `REPLY_POLL_MS`. A live
/// streaming window can be shorter than the reply cadence (muse-A build 17: ~0.68 s, which fell
/// between two 1.5 s polls and was never seen), so `REPLY_POLL_MS / REPLY_TICK_MS` ticks of the
/// cheap flag probe sit between two reply reads. `REPLY_POLL_MS % REPLY_TICK_MS` must be 0.
const REPLY_TICK_MS: u64 = 300;
/// Cheap streaming-flag probes between two full reply reads (`REPLY_POLL_MS / REPLY_TICK_MS`).
const REPLY_TICKS_PER_POLL: u32 = (REPLY_POLL_MS / REPLY_TICK_MS) as u32;
/// Identical consecutive reads count as "the reply has settled": the candidate read plus
/// `need_stable` equal reads, i.e. `need_stable * REPLY_POLL_MS` of silence (3.0 s with two
/// polls). A turn that saw the streaming flag on needs one more equal read
/// (`REPLY_STABLE_POLLS + 1` = 4.5 s): live muse-B showed the body still growing ~316 ms after
/// `data-hatch-markdown-streaming` cleared.
const REPLY_STABLE_POLLS: u32 = 2;
/// One retry for the pre-send bubble snapshot before giving up on the identity guard.
const REPLY_SNAPSHOT_RETRY_MS: u64 = 400;
/// Re-snapshot delays when the page reports zero assistant bubbles **or the snapshot fails
/// outright** (`snapshot_needs_retry` is `!(ok && count > 0)`): right after an account switch
/// (or a new side chat) the old bubbles may still be on their way into the DOM, so an empty
/// snapshot is not proof of an empty page (B1). Waits 300 ms, then 500 ms, re-stamping.
const REPLY_EMPTY_SNAPSHOT_MS: [u64; 2] = [300, 500];
/// Cold-start budget for the first composer wait of a turn. A hibernated or freshly created
/// WebView2 on muse.ai can take tens of seconds before the composer mounts — and the first
/// navigation can fail outright (`chrome-error://`) before a second one loads: measured on the
/// live site, 15 s failed every cold turn, 45 s still failed when the first navigation timed out
/// at ~36 s and the composer only appeared at 53.7 s. 90 s covers a failed navigation plus a
/// reload inside a single attempt.
const FIRST_COMPOSER_TIMEOUT_MS: u64 = 90_000;
/// On muse.ai a send that yields neither the streaming flag nor a reply bubble for this long
/// is treated as lost (composer still settling after a switch) and the prompt is injected once
/// more. The site can still answer both sends; the late answer of the earlier send is absorbed
/// by the resend tail below.
const REPLY_STALL_RESEND_MS: u64 = 30_000;
const REPLY_STALL_MAX_RESENDS: u32 = 1;
/// After a turn that resent the prompt settles on a reply, the *other* send may still be
/// answered (the site queues both requests). The turn keeps watching for a second fresh bubble
/// for one more stall window and absorbs it, so the leftover answer is already in the DOM when
/// the next turn snapshots (and is therefore stamped stale) instead of landing in the next
/// turn's wait window as an unstamped "fresh" reply. Expires after this long → return the first
/// answer.
const REPLY_RESEND_TAIL_MS: u64 = 30_000;
/// Upper bound for one node dispatch (an LLM answer can take minutes).
const REPLY_TIMEOUT_MS: u64 = 240_000;
/// The DOM extractor clips the reply at this many chars before it reaches the contract parser.
const REPLY_MAX_CHARS: usize = 32_000;

/// Snapshot of the assistant bubbles already in the page, taken *before* the prompt is injected.
///
/// Every bubble is stamped with `data-muse-seen="<token>"`, so a later poll can tell "a bubble
/// that was already here" from "a bubble this answer created" by element identity instead of
/// text. The old rule compared the reply text against the pre-send keys and could not accept an
/// answer that repeated the previous bubble word for word (it waited out the whole 240 s budget
/// and returned a timeout).
///
/// On the live muse.ai site `open_new_side_chat` toggles the chat-switcher panel, which can make
/// the extractor read an empty baseline; when the panel closes the old bubble would then count as
/// a fresh reply while the real answer is still streaming (seen twice on muse-A:
/// `proj-1a2894b9521-0`, `proj-1a2895336c2-0`). The stamp is what closes that hole: the old
/// bubble still carries the token, so it can never be fresh again.
///
/// `keys` is only the fallback for when the guard probe itself fails: React remounting the list
/// drops the stamp together with the old DOM node (inferred, not reproduced), and then the old
/// text rules in `reply_is_stale` still apply. `count` is returned for diagnostics only (it goes
/// into the timeout message).
///
/// Each bubble also gets `data-muse-h` = a 32-bit FNV-1a hash of its pre-send **body text**
/// (`bodyKey`: text nodes of the bubble minus buttons, `data-copy-exclude` blocks and
/// `.hatch-md-code-header` labels — a copy button flipping to 已复制 or a re-rendered code header
/// must not look like a rewritten answer). The guard recomputes that hash on the stamp owner and
/// reports a stamped element as fresh only when the body changed since the send (the answer was
/// written into an existing bubble). Both sides hash the same text nodes, so the ```diff fence
/// the extractor rebuilds (and `innerText` drops) cannot skew the comparison — a text comparison
/// against the extractor output would have read a fenced old bubble as "new".
///
/// Each bubble text is trimmed and clipped exactly like `extract_last_reply_script` does
/// (`slice(0, MAX_LEN) + '…'`), so an over-long old bubble still yields the same key as the
/// clipped reply the extractor would return. The whitespace class is Unicode `White_Space`,
/// matching Rust's `char::is_whitespace` in `reply_key` (JS `\s` differs on U+0085 / U+FEFF).
const ASSISTANT_BUBBLES_TEMPLATE: &str = r##"(() => {
  const MAX_LEN = __MAX_LEN__;
  const TOKEN = __TOKEN__;
  const WS = /[\t\n\v\f\r \u0085\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]/g;
  const key = (s) => {
    const t = (s || '').trim();
    const clipped = t.length > MAX_LEN ? t.slice(0, MAX_LEN) + '…' : t;
    return clipped.replace(WS, '');
  };
  const hash = (s) => {
    let h = 2166136261;
    for (let i = 0; i < s.length; i++) { h ^= s.charCodeAt(i); h = Math.imul(h, 16777619); }
    return (h >>> 0).toString(36);
  };
  const bodyKey = (el) => {
    const parts = [];
    const skip = (n) => n.nodeType === 1 && (n.tagName === 'BUTTON' || n.getAttribute('data-copy-exclude') !== null || (n.getAttribute('class') || '').indexOf('hatch-md-code-header') >= 0);
    const walk = (n) => {
      if (n.nodeType === 3) { parts.push(n.nodeValue); return; }
      if (n.nodeType !== 1) return;
      if (skip(n)) return;
      for (let c = n.firstChild; c; c = c.nextSibling) walk(c);
    };
    walk(el);
    return key(parts.join(' '));
  };
  const keys = [];
  let count = 0;
  for (const el of document.querySelectorAll('[class*="hatch-agent-bubble-bg"]')) {
    if (!el || el.tagName === 'BUTTON') continue;
    if (el.querySelector('textarea, input')) continue;
    count += 1;
    const a = key(el.innerText);
    const b = key(el.textContent);
    try {
      el.setAttribute('data-muse-seen', TOKEN);
      el.setAttribute('data-muse-h', hash(bodyKey(el)));
    } catch (e) {}
    if (a) keys.push(a);
    if (b && b !== a) keys.push(b);
  }
  return { count, keys };
})()"##;

fn assistant_bubbles_script(max_chars: usize, token: &str) -> String {
    ASSISTANT_BUBBLES_TEMPLATE
        .replace("__MAX_LEN__", &max_chars.to_string())
        .replace("__TOKEN__", &format!("\"{token}\""))
}

/// Identity of the element the extractor just read.
///
/// `extract_last_reply_script` tags its chosen element with `data-muse-pick="<seq>"` on every
/// call (`markPick`); `last_reply` reads that sequence number in the *same* eval as the reply
/// text, so the guard looks up exactly the element that produced `current` even if another
/// caller runs the extractor in between (if a later call re-tagged that element the lookup simply
/// misses and the poll is stale for one tick). It then looks for the pre-send stamp
/// `data-muse-seen="<token>"` on the element, an ancestor, or a visible descendant (Tier 2 can
/// pick a wrapper that contains a stamped bubble; hidden opacity-0 duplicates do not count) and
/// compares that owner's body hash: unchanged = the old bubble (stale), changed = the answer was
/// written into an existing element (fresh). No comparison against the extractor output is
/// involved, which is what makes a verbatim repeat acceptable.
///
/// `id` is a per-element id stamped on first sight and stable across polls, so a bubble that
/// React re-creates mid-answer resets the two-equal-poll count instead of being read as settled.
/// A stamped element whose `data-muse-h` no longer matches its content was rewritten in place
/// since the send (the answer landed in an existing bubble) and is reported fresh; a stamp with
/// no hash attribute stays stale. `count` is returned for diagnostics only.
const BUBBLE_GUARD_TEMPLATE: &str = r##"(() => {
  const MAX_LEN = __MAX_LEN__;
  const TOKEN = __TOKEN__;
  const SEQ = __SEQ__;
  const SEL = '[data-muse-seen="' + TOKEN + '"]';
  const WS = /[\t\n\v\f\r \u0085\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]/g;
  const key = (s) => {
    const t = (s || '').trim();
    const clipped = t.length > MAX_LEN ? t.slice(0, MAX_LEN) + '…' : t;
    return clipped.replace(WS, '');
  };
  const hash = (s) => {
    let h = 2166136261;
    for (let i = 0; i < s.length; i++) { h ^= s.charCodeAt(i); h = Math.imul(h, 16777619); }
    return (h >>> 0).toString(36);
  };
  const bodyKey = (el) => {
    const parts = [];
    const skip = (n) => n.nodeType === 1 && (n.tagName === 'BUTTON' || n.getAttribute('data-copy-exclude') !== null || (n.getAttribute('class') || '').indexOf('hatch-md-code-header') >= 0);
    const walk = (n) => {
      if (n.nodeType === 3) { parts.push(n.nodeValue); return; }
      if (n.nodeType !== 1) return;
      if (skip(n)) return;
      for (let c = n.firstChild; c; c = c.nextSibling) walk(c);
    };
    walk(el);
    return key(parts.join(' '));
  };
  const el = SEQ ? document.querySelector('[data-muse-pick="' + SEQ + '"]') : null;
  let count = 0;
  for (const b of document.querySelectorAll('[class*="hatch-agent-bubble-bg"]')) {
    if (!b || b.tagName === 'BUTTON') continue;
    if (b.querySelector('textarea, input')) continue;
    count += 1;
  }
  if (!el) return { count, fresh: false, id: '', picked: false };
  const vis = (n) => {
    if (!n) return false;
    if (n.checkVisibility) return n.checkVisibility({ opacityProperty: true, visibilityProperty: true });
    const r = n.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  };
  const owner = el.closest(SEL) || Array.from(el.querySelectorAll(SEL)).find((n) => vis(n)) || null;
  let fresh = true;
  if (owner) {
    const hOld = owner.getAttribute('data-muse-h') || '';
    const hNow = hash(bodyKey(owner));
    fresh = hOld !== '' && hOld !== hNow;
  }
  let id = el.getAttribute('data-muse-bid') || '';
  if (!id) {
    const n = (window.__museBidSeq = (window.__museBidSeq || 0) + 1);
    id = 'bid-' + n;
    try { el.setAttribute('data-muse-bid', id); } catch (e) {}
  }
  return { count, fresh, id, picked: true };
})()"##;

fn bubble_guard_script(token: &str, seq: u64, max_chars: usize) -> String {
    BUBBLE_GUARD_TEMPLATE
        .replace("__MAX_LEN__", &max_chars.to_string())
        .replace("__TOKEN__", &format!("\"{token}\""))
        .replace("__SEQ__", &seq.to_string())
}

fn reply_key(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

/// True while muse.ai is still writing the reply.
///
/// Live probes (2026-12-19, muse-A `proj-1a28c187737-4`, muse-B `proj-1a28c18eb72-5`) show
/// `data-hatch-markdown-streaming="true"` on the `.prose` and `aria-busy="true"` on the bubble
/// container while the answer streams, both back to `false` before the last tokens land
/// (muse-B: `streaming=false` at t+4.7 s while the reply grew 101 -> 111 chars until t+5.0 s).
/// While the flag is on the extractor leaves a half-written ```lang body unfenced; once it
/// clears, `withFences` closes the fence on whatever body exists, so a read that lands there is
/// a syntactically complete but truncated reply. Polling this flag keeps those reads from
/// counting toward the two stable polls; the trailing ~300 ms is still covered by the two-poll
/// rule. Neither attribute is `true` on an idle chat page (checked on both accounts).
const REPLY_STREAMING_TEMPLATE: &str = r##"(() => {
  const vis = (el) => {
    if (!el) return false;
    if (el.checkVisibility) {
      if (!el.checkVisibility({ opacityProperty: true, visibilityProperty: true })) return false;
    } else {
      const st0 = window.getComputedStyle(el);
      if (st0.display === 'none' || st0.visibility === 'hidden' || parseFloat(st0.opacity) === 0) return false;
    }
    // opacity-0 ancestors (muse.ai has an `opacity-0 pointer-events-none` duplicate column in the
    // side-chat panel): checkVisibility above already walks them, this covers older runtimes.
    for (let node = el; node && node.nodeType === 1; node = node.parentElement) {
      if (parseFloat(window.getComputedStyle(node).opacity) === 0) return false;
    }
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  };
  if (Array.from(document.querySelectorAll('[data-hatch-markdown-streaming="true"]')).some(vis)) return true;
  return Array.from(document.querySelectorAll('[aria-busy="true"]')).some(vis);
})()"##;

/// `Ok(true)` while streaming, `Ok(false)` when settled. `Err` means the probe itself failed
/// (eval timeout / script error): the poll then falls through to the stale + two-equal-poll
/// rules and keeps the error for the timeout message.
async fn reply_is_streaming(win: &tauri::WebviewWindow) -> Result<bool, String> {
    match eval_value(win, REPLY_STREAMING_TEMPLATE, 4_000).await {
        Ok(Value::Bool(b)) => Ok(b),
        Ok(other) => Err(format!("streaming probe returned {other}")),
        Err(e) => Err(e),
    }
}

/// Result of `BUBBLE_GUARD_TEMPLATE`: whether the element the extractor read is new this turn
/// and a stable per-element id for the two-equal-poll check.
#[derive(Debug, Clone, PartialEq, Eq)]
struct BubbleGuard {
    fresh: bool,
    id: String,
}

fn parse_bubble_guard(v: &Value) -> Option<BubbleGuard> {
    let o = v.as_object()?;
    Some(BubbleGuard {
        fresh: o.get("fresh")?.as_bool()?,
        id: o.get("id")?.as_str()?.to_string(),
    })
}

/// Pre-send bubble snapshot: the stamp token and the keys of the bubbles that existed before the
/// prompt was sent (only used when the guard probe itself fails). `count` and `err` are
/// diagnostics for the timeout message.
struct BubbleBaseline {
    ok: bool,
    token: String,
    keys: Vec<String>,
    count: usize,
    err: Option<String>,
}

/// True when `current` cannot be this turn's answer yet.
///
/// With a guard (`guard = Some`) the decision is purely by element identity: the bubble the
/// extractor read must not carry the pre-send stamp. Text is never compared on this path, so a
/// bot that answers with the same words as its previous bubble is still accepted (the old rule
/// compared text and burned the whole 240 s budget on it).
///
/// Without a guard (the snapshot or the guard probe failed) the old text-only rules apply:
/// empty, equal to the pre-send baseline, or the text of a bubble that existed before the send.
fn reply_is_stale(
    current: &str,
    baseline: &str,
    before_bubbles: &[String],
    guard: Option<&BubbleGuard>,
) -> bool {
    if current.is_empty() {
        return true;
    }
    match guard {
        Some(g) => !g.fresh,
        None => {
            if current == baseline {
                return true;
            }
            let key = reply_key(current);
            !key.is_empty() && before_bubbles.iter().any(|b| *b == key)
        }
    }
}

/// Runs the extractor and reads `window.__musePick` in the same eval, so the returned sequence
/// number is the `data-muse-pick` tag of the element that produced this exact text.
async fn last_reply(win: &tauri::WebviewWindow) -> Option<(String, u64)> {
    let script = format!(
        "(() => {{ const s = {}; return {{ s: s == null ? '' : String(s), seq: window.__musePick || 0 }}; }})()",
        extract_last_reply_script(REPLY_MAX_CHARS)
    );
    match eval_value(win, &script, 4_000).await {
        Ok(Value::Object(o)) => {
            let text = o.get("s").and_then(Value::as_str).unwrap_or("").trim().to_string();
            let seq = o.get("seq").and_then(Value::as_u64).unwrap_or(0);
            if text.is_empty() {
                None
            } else {
                Some((text, seq))
            }
        }
        _ => None,
    }
}

/// Stamps every assistant bubble currently in the page with `token` and snapshots their keys.
/// One retry with the same token: a partially stamped page is fine (the second pass re-stamps
/// everything), a missing snapshot is not — without it the identity guard is off for the turn.
async fn mark_assistant_bubbles(win: &tauri::WebviewWindow) -> BubbleBaseline {
    let token = format!("m{}", now_ms());
    stamp_bubbles_tries(win, &token, 2).await
}

/// True while the pre-send snapshot is still unusable: it failed, or it saw no bubble at all.
/// Right after an account switch (or a new side chat) that is not proof of an empty page (B1).
fn snapshot_needs_retry(b: &BubbleBaseline) -> bool {
    !(b.ok && b.count > 0)
}

/// Same stamp, a single attempt. Used for the post-send pass: a retry there would wait another
/// `REPLY_SNAPSHOT_RETRY_MS` and could stamp a reply that arrived in between (and a stamped
/// reply is rejected for the rest of the turn).
async fn stamp_bubbles_once(win: &tauri::WebviewWindow, token: &str) -> BubbleBaseline {
    stamp_bubbles_tries(win, token, 1).await
}

async fn stamp_bubbles_tries(
    win: &tauri::WebviewWindow,
    token: &str,
    tries: u32,
) -> BubbleBaseline {
    let script = assistant_bubbles_script(REPLY_MAX_CHARS, token);
    let mut last_err: Option<String> = None;
    for attempt in 0..tries {
        match eval_value(win, &script, 4_000).await {
            Ok(Value::Object(o)) => {
                let keys = o
                    .get("keys")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                let count = o.get("count").and_then(Value::as_u64).unwrap_or(0) as usize;
                return BubbleBaseline {
                    ok: true,
                    token: token.to_string(),
                    keys,
                    count,
                    err: None,
                };
            }
            Ok(other) => last_err = Some(format!("snapshot returned {other}")),
            Err(e) => last_err = Some(e),
        }
        if attempt + 1 < tries {
            tokio::time::sleep(Duration::from_millis(REPLY_SNAPSHOT_RETRY_MS)).await;
        }
    }
    BubbleBaseline {
        ok: false,
        token: token.to_string(),
        keys: Vec::new(),
        count: 0,
        err: last_err,
    }
}

/// Fold the post-send stamp pass into the pre-send baseline. Everything the late pass sees
/// existed when the prompt was sent, so its keys also count as "old" for the text fallback, and
/// a late pass that succeeds after a failed pre-send snapshot still enables the identity guard
/// (and clears the stale snapshot error). `count` is the larger of the two passes, never their
/// sum: the late pass sees a superset of the bubbles the pre-send snapshot saw.
fn absorb_late_bubbles(base: &mut BubbleBaseline, late: BubbleBaseline) {
    if !late.ok {
        if let Some(e) = late.err {
            base.err = Some(match base.err.take() {
                // both passes failed: keep the pre-send error and append the late one, so the
                // timeout message shows why neither the baseline nor the post-send pass worked
                Some(pre) => format!("{pre}；补拍：{e}"),
                None => e,
            });
        }
        return;
    }
    base.ok = true;
    base.err = None;
    for k in late.keys {
        if !base.keys.iter().any(|x| *x == k) {
            base.keys.push(k);
        }
    }
    base.count = base.count.max(late.count);
}

async fn read_bubble_guard(
    win: &tauri::WebviewWindow,
    token: &str,
    seq: u64,
) -> Option<BubbleGuard> {
    match eval_value(win, &bubble_guard_script(token, seq, REPLY_MAX_CHARS), 4_000).await {
        Ok(v) => parse_bubble_guard(&v),
        Err(_) => None,
    }
}

/// Whether a `muse.ai` turn that has shown no sign of life should re-inject the prompt once.
///
/// Pure so the decision can be tested without a webview: fewer than `REPLY_STALL_MAX_RESENDS`
/// re-injection attempts so far (a failed attempt counts), muse host only, the streaming flag was
/// never seen, no non-stale reply was ever read (`candidate` is empty — an empty read takes the
/// stale branch and leaves it alone), and the stall window has elapsed.
fn stall_resend_due(
    attempts: u32,
    muse: bool,
    saw_streaming: bool,
    candidate_empty: bool,
    past_stall: bool,
) -> bool {
    attempts < REPLY_STALL_MAX_RESENDS && muse && !saw_streaming && candidate_empty && past_stall
}

/// Whether the resend tail watch is over: the other send's late bubble settled, or the
/// one-window watch expired. Either way the turn returns the answer it already settled on —
/// the late bubble (when it showed up) is now in the DOM, so the next turn's pre-send snapshot
/// stamps it stale instead of reading it as its own reply.
fn resend_tail_done(other_settled: bool, past_tail: bool) -> bool {
    other_settled || past_tail
}

async fn run_prompt_in_webview(
    app: AppHandle,
    account_id: String,
    prompt: String,
) -> Result<NodeOutput, String> {
    let state = app.state::<AppState>();
    let account = {
        let inner = state.inner.lock().map_err(|_| lock_err())?;
        inner
            .book
            .accounts
            .iter()
            .find(|a| a.id == account_id)
            .cloned()
            .ok_or_else(|| format!("unknown account: {account_id}"))?
    };

    // Bring the account on stage (creates the webview if it was hibernated) and open a fresh chat.
    let win = activate_window(&app, &state, &account).await?;
    if !wait_for_composer(&win, FIRST_COMPOSER_TIMEOUT_MS, &account.url).await {
        return Err(format!(
            "「{}」输入框加载超时，请确认已登录并处于对话页",
            account.name
        ));
    }
    if is_muse_host(&account.url) {
        open_new_side_chat(&win).await;
        tokio::time::sleep(Duration::from_millis(SIDE_CHAT_SETTLE_MS)).await;
        wait_for_composer(&win, SIDE_CHAT_COMPOSER_TIMEOUT_MS, NO_RELOAD_URL).await;
    }

    // Baseline = whatever the last assistant bubble says before we send; a reply that never
    // changes from it is treated as "no answer yet". `bubbles` stamps every bubble that already
    // exists (even ones the extractor cannot see right now) with a run token, so an old bubble
    // that becomes visible again can never be accepted as the answer, while an answer that
    // repeats the previous text verbatim is still accepted (it is a new element).
    let baseline = last_reply(&win).await.map(|(s, _)| s).unwrap_or_default();
    let mut bubbles = mark_assistant_bubbles(&win).await;
    // B1: after switching accounts (or opening a new side chat) the old bubbles can still be on
    // their way into the DOM — and the probe itself can still be talking to the previous page —
    // so neither a zero-bubble snapshot nor a failed one proves the page is empty. Wait and
    // re-stamp before sending; `empty_retries` goes into the timeout diagnostics.
    let mut empty_retries = 0u32;
    for delay in REPLY_EMPTY_SNAPSHOT_MS {
        if !snapshot_needs_retry(&bubbles) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(delay)).await;
        bubbles = mark_assistant_bubbles(&win).await;
        empty_retries += 1;
    }
    if !inject_message(&win, &prompt, true).await {
        return Err(format!("「{}」写入输入框失败", account.name));
    }
    // Second net for the same late render: bubbles that show up between the snapshot and the
    // send (or after a snapshot that already saw one bubble) are still old bubbles, so re-stamp
    // everything with the same run token right after the send. Unconditional on muse.ai — a
    // re-stamp is idempotent for already stamped bubbles and the pass is single-attempt (no
    // 400 ms retry window that could catch the real reply). Mock hosts skip it, so a 200 ms mock
    // reply can never be stamped.
    let mut late_added = 0usize;
    let mut late_rescued = false;
    if is_muse_host(&account.url) {
        let late = stamp_bubbles_once(&win, &bubbles.token).await;
        let before_late = bubbles.count;
        let pre_ok = bubbles.ok;
        absorb_late_bubbles(&mut bubbles, late);
        if bubbles.ok && pre_ok && bubbles.count > before_late {
            // only growth of an already usable snapshot is "new bubbles"; when the pre-send
            // snapshot failed, `before_late` is just 0 and says nothing about growth
            late_added = bubbles.count - before_late;
        } else if bubbles.ok && !pre_ok {
            late_rescued = true;
        }
    }

    let deadline = tokio::time::Instant::now() + Duration::from_millis(REPLY_TIMEOUT_MS);
    let mut candidate = String::new();
    let mut candidate_id = String::new();
    let mut stable = 0u32;
    // a turn that saw the streaming flag on needs one extra equal read before settling
    let mut need_stable = REPLY_STABLE_POLLS;
    let mut probe_err: Option<String> = None;
    // ticks of the cheap flag probe since the last full reply read; `err_ticks` counts probe
    // failures so an alternating ok/err probe can never starve the full read (Ok(true) resets
    // `ticks_since_reply`, an Err does not)
    let mut ticks_since_reply = 0u32;
    let mut err_ticks = 0u32;
    let mut saw_streaming = false;
    // successful re-injections and failed ones are counted separately: `stall_resend_due` is fed
    // their sum (attempts), and the timeout message reports each only when it is non-zero
    let mut resend_ok = 0u32;
    let mut resend_failed = 0u32;
    let stall_at = tokio::time::Instant::now() + Duration::from_millis(REPLY_STALL_RESEND_MS);
    // Resend tail watch: set once the turn has its answer while `resend_ok + resend_failed > 0`.
    // `tail_deadline` is the end of the one-window watch for the other send's late bubble.
    let mut settled: Option<String> = None;
    let mut settled_id = String::new();
    let mut tail_deadline = deadline;
    let mut tail_candidate = String::new();
    let mut tail_id = String::new();
    let mut tail_stable = 0u32;
    loop {
        tokio::time::sleep(Duration::from_millis(REPLY_TICK_MS)).await;
        // deadline first: no eval round-trip starts once the budget is gone
        if tokio::time::Instant::now() >= deadline {
            break;
        }
        match reply_is_streaming(&win).await {
            Ok(true) => {
                // Still writing: drop the candidate so the two stable polls only start counting
                // once the streaming flag has cleared (see REPLY_STREAMING_TEMPLATE). One extra
                // equal read covers the ~300 ms tail that can still land after the flag clears.
                // The flag is sampled every REPLY_TICK_MS, so a streaming window shorter than
                // REPLY_POLL_MS still lands in this arm; the full reply read is then deferred a
                // whole poll from here (same cadence as before, just aligned to the flag).
                saw_streaming = true;
                need_stable = REPLY_STABLE_POLLS + 1;
                stable = 0;
                candidate.clear();
                candidate_id.clear();
                ticks_since_reply = 0;
            }
            other => {
                if let Err(e) = other {
                    probe_err = Some(e);
                    err_ticks += 1;
                } else {
                    err_ticks = 0;
                }
                ticks_since_reply += 1;
                if ticks_since_reply < REPLY_TICKS_PER_POLL && err_ticks < REPLY_TICKS_PER_POLL {
                    continue;
                }
                ticks_since_reply = 0;
                err_ticks = 0;
                // extractor first: it tags the element it read (`data-muse-pick`) and returns
                // that tag with the text; the guard probe then asks whether that exact element
                // carries the pre-send stamp
                let (current, seq) = last_reply(&win).await.unwrap_or((String::new(), 0));
                let guard = if bubbles.ok {
                    read_bubble_guard(&win, &bubbles.token, seq).await
                } else {
                    None
                };
                let current_id = guard.as_ref().map(|g| g.id.clone()).unwrap_or_default();
                if settled.is_some() {
                    // The turn already has its answer, but it resent the prompt, so the other
                    // send can still answer. Keep watching until `tail_deadline`: a *different*
                    // fresh bubble that settles is the late answer, and once it is in the DOM
                    // the next turn's snapshot stamps it stale instead of reading it as its own.
                    let fresh_other = current_id != settled_id
                        && !reply_is_stale(&current, &baseline, &bubbles.keys, guard.as_ref());
                    if fresh_other && current == tail_candidate && current_id == tail_id {
                        tail_stable += 1;
                    } else if fresh_other {
                        tail_candidate = current;
                        tail_id = current_id;
                        tail_stable = 0;
                    }
                    if resend_tail_done(
                        tail_stable >= need_stable,
                        tokio::time::Instant::now() >= tail_deadline,
                    ) {
                        return Ok(NodeOutput::reply(settled.clone().unwrap_or_default()));
                    }
                } else if reply_is_stale(&current, &baseline, &bubbles.keys, guard.as_ref()) {
                    stable = 0;
                } else if current == candidate && current_id == candidate_id {
                    stable += 1;
                    if stable >= need_stable {
                        if resend_ok + resend_failed == 0 {
                            return Ok(NodeOutput::reply(current));
                        }
                        // a resend happened this turn: hold the answer and watch one more stall
                        // window for the other send's late bubble (see REPLY_RESEND_TAIL_MS)
                        settled = Some(current);
                        settled_id = current_id;
                        tail_deadline = tokio::time::Instant::now()
                            + Duration::from_millis(REPLY_RESEND_TAIL_MS);
                    }
                } else {
                    candidate = current;
                    candidate_id = current_id;
                    stable = 0;
                }
                if stall_resend_due(
                    resend_ok + resend_failed,
                    is_muse_host(&account.url),
                    saw_streaming,
                    candidate.is_empty(),
                    tokio::time::Instant::now() >= stall_at,
                ) {
                    // one shot either way: a failed re-injection also spends the attempt budget,
                    // because `resend_ok + resend_failed` becomes 1 and the helper turns false
                    if inject_message(&win, &prompt, true).await {
                        resend_ok += 1;
                    } else {
                        resend_failed += 1;
                    }
                    // no stall_at reset: the attempt budget is spent either way, so the helper
                    // can never fire again in this turn
                }
            }
        }
    }
    // a streaming tick during the resend tail clears `candidate`; the answer already settled on
    // is still this turn's reply, so restore it before the timeout branch inspects `candidate`
    if candidate.is_empty() {
        if let Some(done) = settled.take() {
            candidate = done;
        }
    }
    if candidate.is_empty() {
        let mut suffix = String::new();
        if let Some(e) = &probe_err {
            suffix.push_str(&format!("；流式探针失败：{e}"));
        }
        // `bubbles.err` holds the pre-send error when the snapshot failed, and the late-pass
        // error when the pre-send snapshot was fine but the post-send pass failed — name them
        // differently so "气泡快照失败" never sits next to "发送前气泡 N 个"
        if let Some(e) = &bubbles.err {
            if bubbles.ok {
                suffix.push_str(&format!("；补拍失败：{e}"));
            } else {
                suffix.push_str(&format!("；气泡快照失败：{e}"));
            }
        }
        if bubbles.ok {
            suffix.push_str(&format!("；发送前气泡 {} 个", bubbles.count));
        }
        if empty_retries > 0 {
            suffix.push_str(&format!("；空快照重拍 {empty_retries} 次"));
        }
        if late_added > 0 {
            suffix.push_str(&format!("；补拍新增 {late_added} 个气泡"));
        }
        if late_rescued {
            suffix.push_str("；补拍救回气泡快照");
        }
        if resend_ok > 0 {
            suffix.push_str(&format!("；停滞补发 {resend_ok} 次"));
        }
        if resend_failed > 0 {
            suffix.push_str(&format!("；停滞补发失败 {resend_failed} 次"));
        }
        Err(format!(
            "等待「{}」回复超时（{}s）{}",
            account.name,
            REPLY_TIMEOUT_MS / 1000,
            suffix
        ))
    } else {
        // Partial reply: let the contract parser mark it (usually status = unknown).
        Ok(NodeOutput::reply(candidate))
    }
}

pub struct WebviewRunner {
    pub app: AppHandle,
}

/// One webview turn at a time per account.
///
/// An account has exactly one webview window with one composer and one reply DOM. Two
/// dispatches on the same account at the same time (two projects that share a bot, or a project
/// plus a manual broadcast) overwrite each other's prompt and both settle on the same reply
/// bubble: the real shell run showed only one of the two prompts ever being sent, and both
/// projects finishing with the identical reply. Different accounts keep running in parallel —
/// each has its own webview (verified: bot A and bot B started 5 ms apart, both completed).
fn account_turn_lock(account_id: &str) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();
    let map = LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = map.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    // entries are never removed: one `Arc` per account id, bounded by the account book's size
    map.entry(account_id.to_string())
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

impl NodeRunner for WebviewRunner {
    fn run(&self, req: &NodeRequest) -> Result<NodeOutput, String> {
        let prompt = req.prompt.clone().ok_or_else(|| {
            format!(
                "node {}: only BotChat nodes can be dispatched to a webview",
                req.node_id
            )
        })?;
        let account_id = req.account_id.clone().ok_or_else(|| {
            format!("node {}: BotChat node is not bound to an account", req.node_id)
        })?;
        let app = self.app.clone();
        // held on the blocking thread for the whole turn: no await in between, so a plain
        // std Mutex is enough. A second dispatch on the same account waits here instead of
        // typing over the first prompt.
        let turn = account_turn_lock(&account_id);
        let _turn = turn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        tauri::async_runtime::block_on(run_prompt_in_webview(app, account_id, prompt))
    }

    /// P8.36: one video driver action on the account's webview (`submit` / `poll` / `cancel` /
    /// `download`). Each call takes the same per-account turn lock as a chat turn, so a video
    /// task and a BotChat never type over each other on one account.
    fn video(&self, action: &VideoAction) -> Result<VideoReply, VideoError> {
        match action {
            VideoAction::Submit(s) => {
                // rev61 (script v4): the submit now includes the attachment step (firstFrame /
                // refImages -> composer file input) under one turn lock; see video_submit.
                let raw = video_submit(&self.app, s, 30_000)?;
                Ok(VideoReply::Task(crate::video_site::task_from(&raw, "submit")?))
            }
            VideoAction::Poll {
                task_id,
                account_id,
                remote_id,
            } => {
                let script = crate::video_site::poll_script(remote_id.as_deref());
                let raw = video_eval(&self.app, account_id, &script, 20_000)?;
                Ok(VideoReply::Task(crate::video_site::task_from(&raw, task_id)?))
            }
            VideoAction::Cancel {
                task_id,
                account_id,
                remote_id,
            } => {
                let script = crate::video_site::cancel_script(remote_id.as_deref());
                let raw = video_eval(&self.app, account_id, &script, 20_000)?;
                // rev58: no stop button on the page means nothing is generating — do not claim
                // the task was cancelled
                if raw.get("status").and_then(Value::as_str) == Some("not_running") {
                    return Err(VideoError::Config(
                        "cancel: no stop button on the page (nothing is generating)".into(),
                    ));
                }
                Ok(VideoReply::Task(crate::video_site::task_from(&raw, task_id)?))
            }
            VideoAction::CloseLightbox { account_id } => {
                // rev58: dismiss the video lightbox directly — no ensure_video_page (an ensure
                // could navigate the page while the modal is open)
                let raw = video_eval_raw(
                    &self.app,
                    account_id,
                    crate::video_site::CLOSE_LIGHTBOX_SCRIPT,
                    10_000,
                )?;
                Ok(VideoReply::Task(crate::video_site::task_from(
                    &raw,
                    "close_lightbox",
                )?))
            }
            VideoAction::Download { account_id, url, .. } => {
                let url = url.clone().ok_or_else(|| {
                    VideoError::Config("download: the task has no result url yet".into())
                })?;
                Ok(VideoReply::Bytes(video_download(&self.app, account_id, &url)?))
            }
        }
    }
}

/// Runs one video script on the account webview: activates the window, makes sure it is on the
/// chat page, then evals the script while holding the per-account turn lock.
fn video_eval(
    app: &AppHandle,
    account_id: &str,
    script: &str,
    timeout_ms: u64,
) -> Result<Value, VideoError> {
    video_eval_with(app, account_id, script, timeout_ms, true)
}

/// P8.38 (rev58): evals without `ensure_video_page` — for scripts that must not navigate the
/// page (closing the lightbox: a page ensure could reload the chat and clear the thread and
/// `window.__musedeskVideoBase`).
fn video_eval_raw(
    app: &AppHandle,
    account_id: &str,
    script: &str,
    timeout_ms: u64,
) -> Result<Value, VideoError> {
    video_eval_with(app, account_id, script, timeout_ms, false)
}

fn video_eval_with(
    app: &AppHandle,
    account_id: &str,
    script: &str,
    timeout_ms: u64,
    ensure_page: bool,
) -> Result<Value, VideoError> {
    let state = app.state::<AppState>();
    let account = video_account(&state, account_id)?;
    let turn = account_turn_lock(account_id);
    let _turn = turn
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    tauri::async_runtime::block_on(async {
        let win = activate_window(app, &state, &account)
            .await
            .map_err(VideoError::Io)?;
        if ensure_page {
            crate::video_site::ensure_video_page(&win, &account.url).await?;
        }
        eval_value(&win, script, timeout_ms)
            .await
            .map_err(VideoError::Io)
    })
}

/// The `Account` a video action runs on (read from the account book, untouched by the action).
fn video_account(
    state: &AppState,
    account_id: &str,
) -> Result<musedesk_runtime::account::Account, VideoError> {
    let inner = state.inner.lock().map_err(|_| VideoError::Io(lock_err()))?;
    inner
        .book
        .accounts
        .iter()
        .find(|a| a.id == account_id)
        .cloned()
        .ok_or_else(|| VideoError::Config(format!("unknown account: {account_id}")))
}

/// P8.41 (script v4): one video `submit` including the attachment step. `firstFrame` /
/// `refImages` are resolved from the project (artifact name / path / data URL) first — a bad
/// ref fails here as a config error before the page is touched. Then the whole sequence
/// (clear leftover attachments -> attach -> wait for the thumbnails -> send) runs under one
/// per-account turn lock, so no other dispatch can type into the composer in between.
///
/// rev61 fix: the clear runs on BOTH paths. A submit without refs used to skip the composer
/// check, so attachments left behind by a failed attach (or a manual upload) were sent along
/// with the next prompt; now the composer is empty (or the clear reports why it is not)
/// before `submit_script` clicks send.
fn video_submit(app: &AppHandle, s: &VideoSubmit, timeout_ms: u64) -> Result<Value, VideoError> {
    let state = app.state::<AppState>();
    let store = workspace(&state);
    let refs = crate::video_site::resolve_ref_images(&store, &s.project_id, s)?;
    let account = video_account(&state, &s.account_id)?;
    let turn = account_turn_lock(&s.account_id);
    let _turn = turn
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    tauri::async_runtime::block_on(async {
        let win = activate_window(app, &state, &account)
            .await
            .map_err(VideoError::Io)?;
        crate::video_site::ensure_video_page(&win, &account.url).await?;
        if refs.is_empty() {
            // no images for this task: only make sure nothing older is still attached
            clear_composer_leftovers(&win).await?;
        } else {
            attach_ref_images(&win, &refs).await?;
        }
        let script = crate::video_site::submit_script(s);
        eval_value(&win, &script, timeout_ms)
            .await
            .map_err(VideoError::Io)
    })
}

/// v4: empties the composer attachment strip — one `移除附件` click per eval (React commits
/// between evals), at most `CLEAR_TICKS` clicks. `left` is the number of buttons still mounted
/// after that click, so `left == 0` means the click removed the last attachment (or there was
/// nothing to remove) and the helper returns `Ok`; the previous revision demanded an extra
/// `removed != true` and reported a "still holds" error on the very tick that emptied the strip.
/// The click that empties the strip still sleeps one tick before returning: the next step
/// (`attach_script`'s `left` guard, or `submit_script`) must not observe a button React is
/// about to unmount. A reply that is still generating (`status: "busy"`) stops the loop:
/// `submit_script` reports `busy` right after, and the composer is not ours to touch while it
/// streams. A missing composer root is `siteChanged` (from the script via `task_from`). More
/// attachments than ticks is a non-retryable `siteChanged` (an `Io` here would retry the same
/// loop).
async fn clear_composer_leftovers(win: &tauri::WebviewWindow) -> Result<(), VideoError> {
    use crate::video_site::{clear_attachment_script, task_from, SITE_SCRIPT_VERSION};
    const CLEAR_TICKS: usize = 24;
    let mut last_left: u64 = 0;
    let mut clicks: usize = 0;
    for _ in 0..CLEAR_TICKS {
        let v = eval_value(win, &clear_attachment_script(), 10_000)
            .await
            .map_err(VideoError::Io)?;
        if v.get("status").and_then(Value::as_str) == Some("busy") {
            return Ok(());
        }
        task_from(&v, "clear")?;
        last_left = v.get("left").and_then(Value::as_u64).unwrap_or(0);
        let removed = v.get("removed").and_then(Value::as_bool) == Some(true);
        if last_left == 0 && !removed {
            // nothing was mounted: the composer was already clean
            return Ok(());
        }
        if !removed {
            // a non-empty strip without a click cannot happen with the current script
            break;
        }
        clicks += 1;
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        if last_left == 0 {
            // that click removed the last attachment; the tick above let React commit it
            return Ok(());
        }
    }
    Err(VideoError::SiteChanged(format!(
        "the composer still holds attachment(s) after {clicks} remove click(s) (left={last_left}, script v{SITE_SCRIPT_VERSION})"
    )))
}

/// P8.41 (script v4): puts every resolved image into the composer's file input, then polls the
/// composer root until every `img[alt="<name>"]` thumbnail is mounted AND the strip holds
/// exactly one `移除附件` button per image (`REF_ATTACH_TIMEOUT_MS`). When the thumbnails do not
/// show up (or the strip count does not match) the leftovers are cleared and the attach eval
/// runs once more — a re-render that dropped the change event leaves the input empty again.
/// Every failed attempt clears the strip, including the last one: nothing that did mount may
/// ride along with a later submit. Still missing after that is a `siteChanged`
/// (non-retryable) that names the images and the script version.
async fn attach_ref_images(
    win: &tauri::WebviewWindow,
    refs: &[crate::video_site::RefImage],
) -> Result<(), VideoError> {
    use crate::video_site::{
        attach_script, attach_state_script, task_from, REF_ATTACH_POLL_MS, REF_ATTACH_TIMEOUT_MS,
        SITE_SCRIPT_VERSION,
    };
    let names: Vec<String> = refs.iter().map(|r| r.name.clone()).collect();
    let mut last_missing: Vec<String> = names.clone();
    let mut last_left: u64 = 0;
    clear_composer_leftovers(win).await?;
    for _ in 0..2 {
        let v = eval_value(win, &attach_script(refs), 30_000)
            .await
            .map_err(VideoError::Io)?;
        task_from(&v, "attach")?;
        let deadline =
            tokio::time::Instant::now() + std::time::Duration::from_millis(REF_ATTACH_TIMEOUT_MS);
        loop {
            let st = eval_value(win, &attach_state_script(&names), 10_000)
                .await
                .map_err(VideoError::Io)?;
            task_from(&st, "attach_state")?;
            let left = st.get("leftovers").and_then(Value::as_u64).unwrap_or(0);
            last_left = left;
            if st.get("ready").and_then(Value::as_bool) == Some(true) && left == names.len() as u64
            {
                return Ok(());
            }
            if st.get("ready").and_then(Value::as_bool) == Some(true) {
                // every thumbnail is there but the strip has more (or fewer) attachments:
                // never send an image the task did not ask for
                last_missing = Vec::new();
            } else {
                last_missing = st
                    .get("missing")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str())
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_else(|| names.clone());
            }
            if tokio::time::Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(REF_ATTACH_POLL_MS)).await;
        }
        // both attempts (not only the retry) clear what did mount: the composer must be empty
        // when we give up so the next submit cannot send a half-attached image list
        if let Err(clear_err) = clear_composer_leftovers(win).await {
            return Err(VideoError::SiteChanged(format!(
                "{}; the composer could not be cleared afterwards either: {} (script v{SITE_SCRIPT_VERSION})",
                attach_failure_detail(&last_missing, last_left, names.len()),
                clear_err.message()
            )));
        }
    }
    Err(VideoError::SiteChanged(format!(
        "{} (script v{SITE_SCRIPT_VERSION})",
        attach_failure_detail(&last_missing, last_left, names.len())
    )))
}

/// The human-readable half of the `attach_ref_images` failure: which image names never showed
/// up, or (empty `missing`) that the strip held a different number of attachments than the
/// task asked for.
fn attach_failure_detail(missing: &[String], left: u64, expected: usize) -> String {
    if missing.is_empty() {
        format!(
            "the composer attachment strip held {left} attachment(s) after attaching {expected} image(s)"
        )
    } else {
        format!(
            "the composer never showed the attachment(s) {} within {} ms (left={left}, expected={expected})",
            missing.join(", "),
            crate::video_site::REF_ATTACH_TIMEOUT_MS
        )
    }
}

/// Starts the in-page fetch (credentials included) and reads `window.__musedeskVideoDl` back
/// until the bytes land, the page reports an error, or 120 s pass.
fn video_download(app: &AppHandle, account_id: &str, url: &str) -> Result<Vec<u8>, VideoError> {
    let start = crate::video_site::download_start_script(url);
    video_eval(app, account_id, &start, 20_000)?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    loop {
        std::thread::sleep(std::time::Duration::from_millis(400));
        let v = video_eval(app, account_id, crate::video_site::DOWNLOAD_READ_SCRIPT, 20_000)?;
        if v.get("done").and_then(Value::as_bool) == Some(true) {
            if let Some(err) = v.get("error").and_then(Value::as_str) {
                return Err(VideoError::Io(err.to_string()));
            }
            let b64 = v.get("base64").and_then(Value::as_str).unwrap_or("");
            let bytes = musedesk_runtime::video::b64_decode(b64).map_err(VideoError::Io)?;
            if bytes.is_empty() {
                return Err(VideoError::Io("the video page returned 0 bytes".into()));
            }
            // script v2: the poll opened the lightbox to mount the player — close it again so
            // the account window goes back to the chat once the bytes are safe on disk.
            // rev58: eval the close script directly (no ensure_video_page — see video_eval_raw)
            let _ = video_eval_raw(app, account_id, crate::video_site::CLOSE_LIGHTBOX_SCRIPT, 10_000);
            return Ok(bytes);
        }
        if std::time::Instant::now() >= deadline {
            return Err(VideoError::Io("video download timed out after 120s".into()));
        }
    }
}

// ---------------------------------------------------------------------------
// Execution commands
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Notice {
    pub level: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectRunReport {
    pub project: Project,
    pub state: GraphState,
    pub notifications: Vec<Notice>,
}

fn report_of(exec: &Executor) -> ProjectRunReport {
    ProjectRunReport {
        project: exec.project.clone(),
        state: exec.state.clone(),
        notifications: exec
            .notifications
            .iter()
            .map(|(level, message)| Notice {
                level: level.clone(),
                message: message.clone(),
            })
            .collect(),
    }
}

fn emit_report(app: &AppHandle, report: &ProjectRunReport) {
    let _ = app.emit("project-changed", report);
}

/// Loads the project + bots, builds an `Executor` (which reloads `state.json` / `cache.json`)
/// and applies `step` on a blocking thread. Steps are exclusive per project: when another step
/// is already in flight for the same project this fails with `STEP_BUSY` instead of building a
/// second `Executor` over the same `state.json` (see `RunningGuard::try_enter`).
async fn run_project_step<F>(
    app: AppHandle,
    project_id: String,
    step: F,
) -> Result<ProjectRunReport, String>
where
    F: FnOnce(&mut Executor, &WebviewRunner, i64) -> Result<(), String> + Send + 'static,
{
    let store = {
        let state = app.state::<AppState>();
        Store::new(state.app_data_dir.join("workspace"))
    };
    let handle = app.clone();
    let report = tauri::async_runtime::spawn_blocking(move || -> Result<ProjectRunReport, String> {
        // the guard lives on the blocking task, not on the async future: it is released exactly
        // when the executor stops (a dropped future must not unregister a still-running step).
        // `try_enter` is the one atomic check-and-claim: a second step for the same project is
        // refused here instead of building a second `Executor` over the same `state.json`.
        let Some(_guard) = RunningGuard::try_enter(&project_id) else {
            return Err(STEP_BUSY.to_string());
        };
        let project = proj_load(&store, &project_id)?;
        let bots = bots_list(&store)?;
        let mut exec = Executor::new(store, project, bots);
        let runner = WebviewRunner { app: handle };
        step(&mut exec, &runner, now_ms())?;
        Ok(report_of(&exec))
    })
    .await
    .map_err(|e| e.to_string())??;

    emit_report(&app, &report);
    Ok(report)
}

#[tauri::command]
pub async fn project_start(
    app: AppHandle,
    project_id: String,
) -> Result<ProjectRunReport, String> {
    run_project_step(app, project_id, |exec, runner, now| exec.start(now, runner)).await
}

#[tauri::command]
pub async fn project_resume(
    app: AppHandle,
    project_id: String,
) -> Result<ProjectRunReport, String> {
    run_project_step(app, project_id, |exec, runner, now| exec.resume(now, runner)).await
}

#[tauri::command]
pub async fn project_pause(
    app: AppHandle,
    project_id: String,
) -> Result<ProjectRunReport, String> {
    run_project_step(app, project_id, |exec, runner, now| exec.pause(now, runner)).await
}

#[tauri::command]
pub async fn project_human_decision(
    app: AppHandle,
    project_id: String,
    node_id: String,
    approve: bool,
    note: Option<String>,
) -> Result<ProjectRunReport, String> {
    run_project_step(app, project_id, move |exec, runner, now| {
        exec.human_decision(&node_id, approve, note, now, runner)
    })
    .await
}

/// Stops a run.
///
/// * a step is in flight (`project_start` / `project_resume` on a blocking thread): drop
///   `cancel.flag` only — the running executor sees it at its next checkpoint (before the next
///   `RunNode`, and between `bot_pool` workers), applies `GraphInput::Cancel` to its own state and
///   saves `state.json`. Building a second `Executor` here would race with it.
/// * nothing is running (e.g. the project is paused): apply `Cancel` right away.
#[tauri::command]
pub async fn project_cancel(
    app: AppHandle,
    project_id: String,
) -> Result<ProjectRunReport, String> {
    let store = {
        let state = app.state::<AppState>();
        Store::new(state.app_data_dir.join("workspace"))
    };
    store.request_cancel(&project_id).map_err(|e| e.to_string())?;
    // report what is persisted on disk: the flag is the whole request while a step is in flight
    let disk_report = |app: &AppHandle, store: &Store, project_id: &str| -> Result<ProjectRunReport, String> {
        let project = proj_load(store, project_id)?;
        let bots = bots_list(store)?;
        let exec = Executor::new(store.clone(), project, bots);
        let report = report_of(&exec);
        emit_report(app, &report);
        Ok(report)
    };
    if is_running(&project_id) {
        return disk_report(&app, &store, &project_id);
    }
    match run_project_step(app.clone(), project_id.clone(), |exec, runner, now| {
        exec.cancel(now, runner)
    })
    .await
    {
        Ok(report) => Ok(report),
        // a step entered the guard between the `is_running` check above and `try_enter`:
        // the flag is already on disk, so the in-flight step will apply it at its next checkpoint
        Err(e) if e == STEP_BUSY => disk_report(&app, &store, &project_id),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_guard_refuses_a_second_step_for_the_same_project() {
        let id = "proj-guard-test-a";
        let first = RunningGuard::try_enter(id);
        assert!(first.is_some());
        assert!(is_running(id));
        assert!(
            RunningGuard::try_enter(id).is_none(),
            "a second step for the same project must be refused"
        );
        assert!(
            is_running(id),
            "a refused step must not clear the existing claim"
        );
        let other = RunningGuard::try_enter("proj-guard-test-b");
        assert!(other.is_some(), "another project is unaffected");
        drop(first);
        assert!(!is_running(id));
        assert!(
            RunningGuard::try_enter(id).is_some(),
            "the guard must be released on drop"
        );
    }

    #[test]
    fn delete_project_is_refused_while_a_step_is_running() {
        let dir = std::env::temp_dir().join(format!("musedesk-delete-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::new(&dir);
        let project = proj_create(
            &store,
            ProjectDraft {
                name: "删除守卫".to_string(),
                member_bot_ids: vec!["bot-1".to_string()],
                ..Default::default()
            },
            1_000,
        )
        .unwrap();
        let guard = RunningGuard::try_enter(&project.id).unwrap();
        let err = delete_project_checked(&store, &project.id).unwrap_err();
        assert!(err.contains("正在运行"), "{err}");
        assert!(
            store.project_dir(&project.id).join("project.json").exists(),
            "a refused delete must keep every file on disk"
        );
        drop(guard);
        assert!(delete_project_checked(&store, &project.id).unwrap());
        assert!(
            !store.project_dir(&project.id).exists(),
            "the project directory is gone after the delete"
        );
        assert!(
            !delete_project_checked(&store, &project.id).unwrap(),
            "deleting an unknown project is a no-op, not an error"
        );
        // a traversal id is refused before it can reach remove_dir_all
        let err = delete_project_checked(&store, "../..").unwrap_err();
        assert!(err.contains("invalid project id"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn account_turn_lock_serialises_one_account_and_keeps_others_parallel() {
        use std::sync::mpsc;
        let first = account_turn_lock("acct-turn-lock-a");
        let held = first.lock().unwrap_or_else(|p| p.into_inner());
        // the same account must wait for the held turn
        let same = account_turn_lock("acct-turn-lock-a");
        let (tx, rx) = mpsc::channel();
        let t = std::thread::spawn(move || {
            let _g = same.lock().unwrap_or_else(|p| p.into_inner());
            tx.send(()).unwrap();
        });
        assert!(
            rx.recv_timeout(Duration::from_millis(150)).is_err(),
            "a second turn on the same account must block while the first is held"
        );
        drop(held);
        assert!(
            rx.recv_timeout(Duration::from_secs(2)).is_ok(),
            "the waiting turn must proceed once the first releases"
        );
        t.join().unwrap();
        // a different account is a different lock (ptr_eq: taking the other lock on this thread
        // would just deadlock if it were the same mutex)
        let other = account_turn_lock("acct-turn-lock-b");
        assert!(
            !Arc::ptr_eq(&first, &other),
            "different accounts must not share the turn lock"
        );
    }

    #[test]
    fn stale_reply_guard_rejects_an_old_bubble_when_the_baseline_was_blinded() {
        // live muse.ai: the side-chat panel toggled by `open_new_side_chat` hides the bubbles
        // while the baseline is read, so baseline == "" and the old bubble is all the extractor
        // sees once the panel closes (proj-1a2894b9521-0, proj-1a2895336c2-0)
        let old = "好，记下了：zmin20133";
        let before = vec![reply_key(old)];
        assert!(reply_is_stale(old, "", &before, None));
        assert!(reply_is_stale("", "", &before, None));
        assert!(!reply_is_stale("PONG-P89", "", &before, None));
    }

    #[test]
    fn stale_reply_guard_matches_bubbles_ignoring_whitespace_and_keeps_the_baseline_check() {
        let before = vec![reply_key("ARTIFACT\nstatus: DONE\nfiles: -")];
        // innerText / textContent line breaks differ from the bubble key
        assert!(reply_is_stale("ARTIFACT  status: DONE files:-", "", &before, None));
        // a render that is still the baseline can never be a fresh answer
        assert!(reply_is_stale("same", "same", &[], None));
        // a genuinely new bubble not in before_bubbles is accepted
        assert!(!reply_is_stale(
            "PONG-B89\n\nARTIFACT\nstatus: DONE\nfiles: -",
            "",
            &before,
            None
        ));
        assert!(!reply_is_stale("PONG-P89", "old baseline", &before, None));
    }

    #[test]
    fn stale_reply_guard_mirrors_the_extractor_clip_and_whitespace_class() {
        // an over-long old bubble is clipped like the extractor does, so the returned reply
        // ("<first REPLY_MAX_CHARS chars>…") still matches its snapshot key
        let clipped = format!("{}…", "A".repeat(REPLY_MAX_CHARS));
        let before = vec![reply_key(&clipped)];
        assert!(reply_is_stale(&clipped, "", &before, None));
        let script = assistant_bubbles_script(REPLY_MAX_CHARS, "tok-1");
        assert!(script.contains(&format!("const MAX_LEN = {REPLY_MAX_CHARS};")));
        assert!(script.contains("t.slice(0, MAX_LEN) + '…'"));
        // Unicode White_Space (U+0085 included) — same set as Rust's char::is_whitespace
        assert!(script.contains("\\u0085"));
    }

    #[test]
    fn bubble_guard_accepts_a_verbatim_repeat_from_a_new_element() {
        // the old rule compared text: a bot answering the same words twice never passed
        // `current == baseline` and ran into the 240 s timeout (live: proj-1a28c495bc9-1,
        // "等待「muse-A」回复超时（240s）" then attempt 2 succeeded). Identity fixes it: the
        // extractor read a bubble that was not stamped before the send.
        let old = "好，记下了：zmin20133";
        let before = vec![reply_key(old)];
        let g = BubbleGuard {
            fresh: true,
            id: "bid-7".into(),
        };
        assert!(!reply_is_stale(old, old, &before, Some(&g)));
        // text is not consulted at all on the identity path
        assert!(!reply_is_stale("完全不同的文本", old, &before, Some(&g)));
        // a reply that still equals the baseline is accepted only because it is a new element
        assert!(!reply_is_stale("same", "same", &[], Some(&g)));
    }

    #[test]
    fn bubble_guard_rejects_a_stamped_bubble_even_when_its_text_is_new() {
        // side-chat toggle: baseline was read while the bubbles were hidden (""), the old bubble
        // shows up again once the panel closes. It carries the pre-send stamp, so it is stale
        // no matter what it says.
        let old = "上一轮的旧回复";
        let before = vec![reply_key(old)];
        let g = BubbleGuard {
            fresh: false,
            id: "bid-1".into(),
        };
        assert!(reply_is_stale(old, "", &before, Some(&g)));
        assert!(reply_is_stale("另一个文本", "", &before, Some(&g)));
        // no picked element / no visible bubble at all -> not fresh either
        let none = BubbleGuard {
            fresh: false,
            id: String::new(),
        };
        assert!(reply_is_stale("x", "", &[], Some(&none)));
        // empty reply is always stale
        let fresh = BubbleGuard {
            fresh: true,
            id: "bid-2".into(),
        };
        assert!(reply_is_stale("", "", &[], Some(&fresh)));
    }

    #[test]
    fn bubble_guard_templates_stamp_and_report_element_identity() {
        let base = assistant_bubbles_script(REPLY_MAX_CHARS, "m12345");
        assert!(base.contains(r#"const TOKEN = "m12345";"#));
        assert!(base.contains("el.setAttribute('data-muse-seen', TOKEN)"));
        // the hash covers body text only: text nodes minus buttons, data-copy-exclude and
        // .hatch-md-code-header labels, so a copy button flipping to 已复制 or a re-rendered code
        // header cannot look like a rewritten answer
        assert!(base.contains("el.setAttribute('data-muse-h', hash(bodyKey(el)))"));
        assert!(base.contains("const bodyKey = (el) => {"));
        assert!(base.contains("n.tagName === 'BUTTON'"));
        assert!(base.contains("n.getAttribute('data-copy-exclude') !== null"));
        assert!(base.contains("indexOf('hatch-md-code-header') >= 0"));
        assert!(base.contains("if (n.nodeType === 3) { parts.push(n.nodeValue); return; }"));
        assert!(base.contains("return key(parts.join(' '));"));
        assert!(!base.contains("hash(a + '\\u0001' + b)"));
        assert!(base.contains("return { count, keys };"));
        let guard = bubble_guard_script("m12345", 7, REPLY_MAX_CHARS);
        assert!(guard.contains(r#"const TOKEN = "m12345";"#));
        assert!(guard.contains("const SEQ = 7;"));
        assert!(guard.contains(&format!("const MAX_LEN = {REPLY_MAX_CHARS};")));
        // looks the picked element up by the sequence number the extractor handed back with the
        // text (not "the last bubble in the DOM", not a global counter read in a second eval)
        assert!(guard.contains(r#"[data-muse-pick="' + SEQ + '"]"#));
        assert!(!guard.contains("window.__musePick"));
        // the stamp is matched with the run token; the owner's content hash decides unchanged
        // (stale) vs rewritten in place (fresh); a hidden descendant never becomes the owner
        assert!(guard.contains(r#"const SEL = '[data-muse-seen="' + TOKEN + '"]';"#));
        assert!(guard.contains(
            "const owner = el.closest(SEL) || Array.from(el.querySelectorAll(SEL)).find((n) => vis(n)) || null;"
        ));
        assert!(guard.contains("const hOld = owner.getAttribute('data-muse-h') || '';"));
        assert!(guard.contains("const hNow = hash(bodyKey(owner));"));
        assert!(guard.contains("fresh = hOld !== '' && hOld !== hNow;"));
        assert!(guard.contains("const bodyKey = (el) => {"));
        assert!(!guard.contains("hash(key(owner.innerText)"));
        assert!(guard.contains("el.setAttribute('data-muse-bid', id)"));
        assert!(guard.contains("return { count, fresh, id, picked: true };"));
        // the extractor must tag its chosen element on every call (theater.ts -> generated here)
        let ex = musedesk_runtime::theater::extract_last_reply_script(32_000);
        assert!(ex.contains("const markPick = (el) => {"));
        assert_eq!(ex.matches("markPick(").count(), 3); // tier 1 (2 returns) + tier 2 return
        assert_eq!(ex.matches("formatOut(withFences(markPick(").count(), 3);
        // the poll loop takes text + seq from one eval, then the guard with that seq, and
        // compares the element id across the two stable polls. Needles are split.
        let src = include_str!("bot_cmds.rs");
        assert!(src.contains(concat!("let (current, seq) = last_reply(&win)", ".await")));
        assert!(src.contains(concat!("read_bubble_guard(&win, &bubbles", ".token, seq).await")));
        assert!(src.contains(concat!("current_id == candidate", "_id")));
        assert!(src.contains(concat!("mark_assistant_bubbles(&win)", ".await;")));
        let i_cur = src.find(concat!("let (current, seq) = last_reply(&win)", ".await")).unwrap();
        let i_guard = src.find(concat!("read_bubble_guard(&win, &bubbles", ".token, seq).await")).unwrap();
        assert!(i_cur < i_guard, "extractor must run before the guard probe");
        // last_reply must read window.__musePick inside the extractor eval
        assert!(src.contains(concat!("seq: window.__musePick", " || 0")));
    }

    #[test]
    fn bubble_guard_parse_rejects_malformed_probe_output() {
        let good: Value = serde_json::from_str(r#"{"count":2,"fresh":true,"id":"bid-1","picked":true}"#).unwrap();
        assert_eq!(
            parse_bubble_guard(&good),
            Some(BubbleGuard {
                fresh: true,
                id: "bid-1".into()
            })
        );
        let stale: Value = serde_json::from_str(r#"{"count":0,"fresh":false,"id":"","picked":false}"#).unwrap();
        assert_eq!(
            parse_bubble_guard(&stale),
            Some(BubbleGuard {
                fresh: false,
                id: String::new()
            })
        );
        // missing id
        let no_id: Value = serde_json::from_str(r#"{"fresh":true}"#).unwrap();
        assert_eq!(parse_bubble_guard(&no_id), None);
        // fresh is not a bool
        let bad_fresh: Value = serde_json::from_str(r#"{"fresh":"yes","id":"bid-1"}"#).unwrap();
        assert_eq!(parse_bubble_guard(&bad_fresh), None);
        // id is not a string / value is not an object
        let bad_id: Value = serde_json::from_str(r#"{"fresh":true,"id":7}"#).unwrap();
        assert_eq!(parse_bubble_guard(&bad_id), None);
        assert_eq!(parse_bubble_guard(&Value::Null), None);
    }

    #[test]
    fn bubble_snapshot_is_retried_once_and_reported_on_timeout() {
        let src = include_str!("bot_cmds.rs");
        assert!(src.contains(concat!("for attempt in 0..", "tries {")));
        assert!(src.contains(concat!("stamp_bubbles_tries(win, &token, ", "2).await")));
        assert!(src.contains(concat!("Duration::from_millis(REPLY_SNAPSHOT", "_RETRY_MS)")));
        // a failed snapshot must leave a diagnostic in the timeout message, not vanish
        assert!(src.contains(concat!("气泡快照失败", "：{e}")));
        assert!(src.contains(concat!("；发送前气泡 ", "{} 个")));
        // `count` / `err` are diagnostics only: the stale decision still takes keys + guard
        assert!(src.contains(concat!(
            "reply_is_stale(&current, &baseline, &bubbles",
            ".keys, guard.as_ref())"
        )));
        assert!(!src.contains(concat!("reply_is_stale(&current, &baseline, &bubbles", ".count")));
        assert!(src.contains(concat!("if let Some(e) = &bubbles", ".err {")));
    }

    #[test]
    fn reply_poll_waits_for_the_streaming_flag_to_clear() {
        // live muse.ai: data-hatch-markdown-streaming="true" on .prose + aria-busy="true" on
        // the bubble container while the answer streams; both absent on an idle page
        assert!(REPLY_STREAMING_TEMPLATE.contains(r#"[data-hatch-markdown-streaming="true"]"#));
        assert!(REPLY_STREAMING_TEMPLATE.contains(r#"[aria-busy="true"]"#));
        // opacity is checked through checkVisibility (walks ancestors) + an explicit ancestor walk
        assert!(REPLY_STREAMING_TEMPLATE.contains("el.checkVisibility({ opacityProperty: true, visibilityProperty: true })"));
        assert!(REPLY_STREAMING_TEMPLATE.contains("node = node.parentElement"));
        // the poll loop must consult streaming before reading the reply, and reset the candidate.
        // Needles are split with concat! so this test's own source text cannot satisfy them.
        let src = include_str!("bot_cmds.rs");
        assert!(src.contains(concat!("match reply_is_streaming(&win)", ".await {")));
        assert!(src.contains(concat!("Ok(true) => {", "\n                // Still writing")));
        assert!(src.contains(concat!("candidate", ".clear();")));
        assert!(src.contains(concat!("流式探针失败", "：{e}")));
        // a turn that saw streaming needs one extra equal read (covers the post-flag tail)
        assert!(src.contains(concat!("let mut need_stable = REPLY_", "STABLE_POLLS;")));
        assert!(src.contains(concat!("need_stable = REPLY_STABLE_", "POLLS + 1;")));
        assert!(src.contains(concat!("if stable >= need_", "stable {")));
        // the streaming flag is sampled on a REPLY_TICK_MS tick while the reply is only read every
        // REPLY_POLL_MS (= REPLY_TICKS_PER_POLL ticks), so a streaming window shorter than the
        // reply cadence still lands in the Ok(true) arm and still costs the extra equal read
        assert_eq!(REPLY_POLL_MS % REPLY_TICK_MS, 0);
        assert_eq!(REPLY_TICKS_PER_POLL, 5);
        assert_eq!(REPLY_TICK_MS, 300);
        assert!(src.contains(concat!("sleep(Duration::from_millis(REPLY_TICK", "_MS))")));
        assert!(src.contains(concat!("let mut ticks_since_reply = ", "0u32;")));
        assert!(src.contains(concat!("ticks_since_reply", " += 1;")));
        assert!(src.contains(concat!("if ticks_since_reply < REPLY_TICKS", "_PER_POLL &&")));
        // reset once in the Ok(true) arm, once after a full reply read
        assert_eq!(src.matches(concat!("ticks_since_reply = ", "0;")).count(), 2);
        // ...and the Ok(true) arm resets it right after need_stable (position, not just count)
        let i_need = src.find(concat!("need_stable = REPLY_STABLE_", "POLLS + 1;")).unwrap();
        let i_reset = src.find(concat!("ticks_since_reply = ", "0;")).unwrap();
        assert!(
            i_need < i_reset && i_reset - i_need < 300,
            "the Ok(true) arm must reset the tick counter"
        );
        // an Err does not starve the full read: a full poll of probe errors forces it
        assert!(src.contains(concat!("let mut err_ticks = ", "0u32;")));
        assert!(src.contains(concat!("err_ticks", " += 1;")));
        assert!(src.contains(concat!("&& err_ticks < REPLY_TICKS", "_PER_POLL {")));
        // the full reply read must sit behind the tick gate (no read on every tick)
        let i_gate = src.find(concat!("if ticks_since_reply < REPLY_TICKS", "_PER_POLL &&")).unwrap();
        let i_read = src.find(concat!("let (current, seq) = last_reply(&win)", ".await")).unwrap();
        assert!(i_gate < i_read, "the reply read must follow the tick gate");
        // the gate skips with `continue`, and the deadline check runs before the flag probe
        let i_cont = src
            .find(concat!(
                "&& err_ticks < REPLY_TICKS_PER_POLL {",
                "\n                    continue;"
            ))
            .unwrap();
        assert!(i_gate < i_cont && i_cont < i_read);
        let i_dl = src.find(concat!("if tokio::time::Instant::now() >= ", "deadline {")).unwrap();
        let i_flag = src.find(concat!("match reply_is_streaming(&win)", ".await {")).unwrap();
        assert!(i_dl < i_flag, "deadline must be checked before the flag probe");
    }

    #[test]
    fn late_stamp_pass_merges_keys_and_recovers_a_failed_snapshot() {
        let mut base = BubbleBaseline {
            ok: true,
            token: "m1".into(),
            keys: vec!["OLD".into()],
            count: 1,
            err: None,
        };
        absorb_late_bubbles(
            &mut base,
            BubbleBaseline {
                ok: true,
                token: "m1".into(),
                keys: vec!["OLD".into(), "LATE".into()],
                count: 2,
                err: None,
            },
        );
        assert_eq!(base.keys, vec!["OLD".to_string(), "LATE".to_string()]);
        // the late pass sees a superset of the same bubbles: count is the max, never the sum
        assert_eq!(base.count, 2);
        assert!(base.ok);

        // a failed late pass leaves keys / count alone but keeps its error for the timeout message
        let mut base2 = BubbleBaseline {
            ok: true,
            token: "m2".into(),
            keys: vec!["A".into()],
            count: 1,
            err: None,
        };
        absorb_late_bubbles(
            &mut base2,
            BubbleBaseline {
                ok: false,
                token: "m2".into(),
                keys: Vec::new(),
                count: 0,
                err: Some("boom".into()),
            },
        );
        assert_eq!(base2.keys, vec!["A".to_string()]);
        assert_eq!(base2.count, 1);
        assert_eq!(base2.err.as_deref(), Some("boom"));

        // a late pass that succeeds after a failed pre-send snapshot enables the identity guard
        let mut base3 = BubbleBaseline {
            ok: false,
            token: "m3".into(),
            keys: Vec::new(),
            count: 0,
            err: Some("snapshot returned null".into()),
        };
        absorb_late_bubbles(
            &mut base3,
            BubbleBaseline {
                ok: true,
                token: "m3".into(),
                keys: vec!["X".into()],
                count: 1,
                err: None,
            },
        );
        assert!(base3.ok);
        assert!(base3.err.is_none(), "a successful late pass clears the pre-send snapshot error");
        assert_eq!(base3.keys, vec!["X".to_string()]);
        assert_eq!(base3.count, 1);

        // both passes fail: the pre-send error is kept and the late one is appended
        let mut base4 = BubbleBaseline {
            ok: false,
            token: "m4".into(),
            keys: Vec::new(),
            count: 0,
            err: Some("pre-boom".into()),
        };
        absorb_late_bubbles(
            &mut base4,
            BubbleBaseline {
                ok: false,
                token: "m4".into(),
                keys: Vec::new(),
                count: 0,
                err: Some("late-boom".into()),
            },
        );
        assert!(!base4.ok);
        assert_eq!(base4.err.as_deref(), Some("pre-boom；补拍：late-boom"));
    }

    #[test]
    fn snapshot_needs_retry_covers_failed_and_empty_snapshots_only() {
        let mk = |ok: bool, count: usize| BubbleBaseline {
            ok,
            token: "m".into(),
            keys: Vec::new(),
            count,
            err: None,
        };
        assert!(snapshot_needs_retry(&mk(false, 0)), "a failed snapshot is retried");
        assert!(snapshot_needs_retry(&mk(true, 0)), "a zero-bubble snapshot is retried");
        assert!(!snapshot_needs_retry(&mk(true, 1)), "one stamped bubble ends the retries");
    }

    #[test]
    fn empty_snapshot_is_retried_and_a_late_bubble_is_stamped_after_send() {
        assert_eq!(REPLY_EMPTY_SNAPSHOT_MS, [300, 500]);
        let src = include_str!("bot_cmds.rs");
        // the empty-snapshot retry runs before the send and stops once a bubble shows up
        let i_retry = src.find(concat!("for delay in REPLY_EMPTY_", "SNAPSHOT_MS {")).unwrap();
        let i_inject = src.find(concat!("if !inject_message(&win, &prompt, ", "true).await {")).unwrap();
        assert!(i_retry < i_inject, "the retry must run before the prompt is sent");
        assert!(src.contains(concat!("if !snapshot_needs_retry(&bubbles", ") {")));
        assert!(src.contains(concat!("let mut empty_retries = ", "0u32;")));
        assert!(src.contains(concat!("empty_retries", " += 1;")));
        // the loop body really sleeps, re-snapshots (new token) and only then counts the retry
        let i_body = src[i_retry..i_inject].to_string();
        let i_sleep = i_body.find(concat!("tokio::time::sleep(Duration::from_millis(", "delay)).await;")).unwrap();
        let i_restamp = i_body.find(concat!("bubbles = mark_assistant_bubbles(&win", ").await;")).unwrap();
        let i_count = i_body.find(concat!("empty_retries", " += 1;")).unwrap();
        assert!(i_sleep < i_restamp && i_restamp < i_count, "sleep -> re-snapshot -> count");
        assert!(i_body.contains(concat!("if !snapshot_needs_retry(&bubbles", ") {\n            break;")));
        // post-send pass: same run token, single attempt, muse.ai only (a 200 ms mock reply
        // must never be stamped)
        let i_late = src.find(concat!("let late = stamp_bubbles_once(&win, &bubbles", ".token).await;")).unwrap();
        assert!(i_inject < i_late, "the late stamp must run after the send");
        assert!(src.contains(concat!("if is_muse_host(&account.url", ") {\n        let late =")));
        assert!(src.contains(concat!("absorb_late_bubbles(&mut bubbles", ", late);")));
        assert!(src.contains(concat!("；空快照重拍 {", "empty_retries} 次")));
        // the single-attempt variant must not sleep/retry, and only it is used after the send
        let i_once = src.find(concat!("async fn stamp_bubbles_once(win: &tauri::WebviewWindow, ", "token: &str) -> BubbleBaseline {")).unwrap();
        let once_body = src[i_once..i_once + 200].to_string();
        assert!(once_body.contains(concat!("stamp_bubbles_tries(win, token, ", "1).await")));
        assert!(src.contains(concat!("async fn stamp_bubbles_tries(", "\n    win: &tauri::WebviewWindow,")));
        assert!(src.contains(concat!("if attempt + 1 < tries {", "\n            tokio::time::sleep(Duration::from_millis(REPLY_SNAPSHOT_RETRY_MS)).await;")));
    }

    #[test]
    fn cold_start_wait_and_stall_resend_are_wired_into_the_turn() {
        // first composer wait gets its own budget (cold WebView2 + muse.ai load)
        assert_eq!(FIRST_COMPOSER_TIMEOUT_MS, 90_000);
        assert_eq!(REPLY_STALL_RESEND_MS, 30_000);
        assert_eq!(REPLY_STALL_MAX_RESENDS, 1);
        // the stall decision itself: one attempt (ok or failed), muse only, never after the
        // streaming flag was seen, never once a non-stale reply was read, only after the window
        assert!(stall_resend_due(0, true, false, true, true), "a quiet muse turn resends after 30 s");
        assert!(!stall_resend_due(1, true, false, true, true), "only one resend attempt");
        assert!(!stall_resend_due(0, false, false, true, true), "mock hosts never resend");
        assert!(!stall_resend_due(0, true, true, true, true), "a streaming turn is alive");
        assert!(!stall_resend_due(0, true, false, false, true), "a reply was already read");
        assert!(!stall_resend_due(0, true, false, true, false), "too early to resend");
        let src = include_str!("bot_cmds.rs");
        assert!(src.contains(concat!("attempts < REPLY_STALL_MAX_RESENDS && muse && ", "!saw_streaming && candidate_empty && past_stall")));
        assert!(src.contains(concat!("if !wait_for_composer(&win, FIRST_COMPOSER_", "TIMEOUT_MS, &account.url).await {")));
        assert!(!src.contains(concat!("wait_for_composer(&win, HANDOFF_COMPOSER_", "TIMEOUT_MS)")));
        // the stall watchdog runs after the send, right after the stale check inside the `other`
        // arm (the only place the full reply read happens), and feeds the helper the real state
        let i_inject = src.find(concat!("if !inject_message(&win, &prompt, ", "true).await {")).unwrap();
        let i_stall = src.find(concat!("if stall_resend_", "due(")).unwrap();
        let i_ok_arm = src.find(concat!("Ok(true) => {", "\n                // Still writing")).unwrap();
        assert!(i_inject < i_stall, "the stall resend must run after the first send");
        // ... and directly after the if/else chain of the `other` arm; the upper bound below also
        // puts the block inside that arm, so no separate arm-order check is needed
        assert!(src.contains(concat!(
            "                    candidate = current;\n",
            "                    candidate_id = current_id;\n",
            "                    stable = 0;\n",
            "                }\n",
            "                if stall_resend_"
        )), "the resend block must close the other arm's if/else chain");
        assert!(src.contains(concat!("stall_resend_due(", "\n                    resend_ok + resend_failed,")));
        assert!(src.contains(concat!("is_muse_host(&account.url),", "\n                    saw_streaming,")));
        assert!(src.contains(concat!("candidate.is_empty(),", "\n                    tokio::time::Instant::now() >= stall_at,")));
        // success and failure are counted apart; both spend the one attempt
        assert!(src.contains(concat!(
            "if inject_message(&win, &prompt, ",
            "true).await {\n",
            "                        resend_ok += 1;\n",
            "                    } else {\n",
            "                        resend_failed += 1;\n",
            "                    }\n"
        )), "the resend block counts a success and a failure apart");
        // the stall clock is assigned once, at its declaration: everything from there to the
        // timeout branch (loop body, both match arms, the resend block) is checked with full-line
        // comments dropped and the whitespace stripped, so `stall_at = x`, `stall_at=x` and
        // `stall_at   = x` all trip it while `>= stall_at,` and a comment mentioning it do not
        let i_tail = src.find(concat!(
            "    if candidate.is_empty() {\n",
            "        let mut suffix = String::new();"
        )).unwrap();
        let decl = concat!("stall_at", " = ");
        let i_decl = src.find(decl).unwrap();
        assert!(i_decl < i_stall && i_stall < i_tail, "the declaration must come before the loop and the timeout branch after it");
        let after_decl = &src[i_decl + decl.len()..i_tail];
        let code_only: String = after_decl
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(code_only.contains("stall_at"), "the slice must reach the stall clock use");
        let compact: String = code_only.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(!compact.contains(concat!("stall_at", "=")), "nothing after the declaration may reassign stall_at");
        // Ok(true) arm marks saw_streaming (once) before it defers the full read
        let i_stream = i_ok_arm;
        let i_flag = src.find(concat!("saw_streaming", " = true;")).unwrap();
        let i_need = src.find(concat!("need_stable = REPLY_STABLE_POLLS + ", "1;")).unwrap();
        assert!(i_stream < i_flag && i_flag < i_need, "saw_streaming is set first in the Ok(true) arm");
        assert_eq!(src.matches(concat!("saw_streaming", " = true;")).count(), 1);
        // diagnostics: snapshot wording fixed, late-pass growth / rescue / failure and resends
        // reported separately ("气泡快照失败" never sits next to "发送前气泡 N 个")
        assert!(src.contains(concat!("；补拍新增 {", "late_added} 个气泡")));
        assert!(src.contains(concat!("；补拍救回气泡", "快照")));
        assert!(src.contains(concat!("；停滞补发 {", "resend_ok} 次")));
        assert!(src.contains(concat!("；停滞补发失败 {", "resend_failed} 次")));
        assert!(src.contains(concat!("if bubbles.ok {", "\n                suffix.push_str(&format!(\"；补拍失败：{e}\"));")));
        assert!(src.contains(concat!("} else {", "\n                suffix.push_str(&format!(\"；气泡快照失败：{e}\"));")));
        // both snapshot passes failing keeps both reasons in the one error string
        assert!(src.contains(concat!("Some(pre) => format!(\"{pre}；补拍：", "{e}\"),")));
        assert!(!src.contains(concat!("气泡快照失败（已重试 1 次）", "：{e}")));
    }

    #[test]
    fn resend_tail_absorbs_the_other_sends_late_reply() {
        // one more stall window after a resent turn settles, then the turn returns its answer
        assert_eq!(REPLY_RESEND_TAIL_MS, 30_000);
        assert!(resend_tail_done(true, false), "the other send's settled bubble ends the tail");
        assert!(resend_tail_done(false, true), "an expired tail ends the watch");
        assert!(!resend_tail_done(false, false), "still watching inside the window");
        let src = include_str!("bot_cmds.rs");
        assert!(src.contains(concat!(
            "fn resend_tail_done(other_settled: bool, past_tail: bool) -> bool {\n",
            "    other_settled || past_tail\n",
            "}"
        )));
        // the tail watch only arms after a resend: a plain turn still returns right away
        let i_settle = src.find(concat!("if stable >= need_stable {", "\n                        if resend_ok + resend_failed == 0 {")).unwrap();
        let i_plain = src.find(concat!("if resend_ok + resend_failed == 0 {", "\n                            return Ok(NodeOutput::reply(current));")).unwrap();
        let i_hold = src.find(concat!("settled = Some(cur", "rent);", "\n                        settled_id = current_id;")).unwrap();
        let i_tail_set = src.find(concat!("tail_deadline = tokio::time::Instant::now()", "\n                            + Duration::from_millis(REPLY_RESEND_TAIL_MS);")).unwrap();
        assert!(i_settle < i_plain && i_plain < i_hold && i_hold < i_tail_set, "plain turns return, resent turns hold and arm the tail");
        assert_eq!(src.matches(concat!("settled = Some(cur", "rent);")).count(), 1);
        // the tail branch runs before the stale / two-equal-poll chain, so a settled turn never
        // re-enters the settle arm (which would keep pushing `tail_deadline` forward)
        let i_guard = src.find(concat!("if settled.is_some() {", "\n                    // The turn already has its answer")).unwrap();
        let i_chain = src.find(concat!("} else if reply_is_stale(&current, &baseline, &bubbles.keys, guard.as_ref()) {")).unwrap();
        assert!(i_guard < i_chain && i_chain < i_settle, "the tail branch heads the chain, the settle arm comes last");
        assert!(src.contains(concat!(
            "let fresh_other = current_id != settled_id\n",
            "                        && !reply_is_stale(&current, &baseline, &bubbles.keys, guard.as_ref());"
        )), "only a different fresh bubble counts as the other send's late answer");
        assert!(src.contains(concat!(
            "if fresh_other && current == tail_candidate && current_id == tail_id {\n",
            "                        tail_stable += 1;\n",
            "                    } else if fresh_other {\n",
            "                        tail_candidate = current;\n",
            "                        tail_id = current_id;\n",
            "                        tail_stable = 0;\n",
            "                    }"
        )), "the late bubble needs the same two-equal-poll settle as the main path");
        assert!(src.contains(concat!(
            "if resend_tail_done(\n",
            "                        tail_stable >= need_stable,\n",
            "                        tokio::time::Instant::now() >= tail_deadline,\n",
            "                    ) {\n",
            "                        return Ok(NodeOutput::reply(settled.clone().unwrap_or_default()));"
        )), "the tail returns the settled answer, never the late bubble");
        // a streaming tick during the tail clears `candidate`; the settled answer is restored
        // before the timeout branch so a slow late reply can never turn the turn into a timeout
        let i_restore = src.find(concat!(
            "if candidate.is_empty() {\n",
            "        if let Some(done) = settled.take() {\n",
            "            candidate = done;\n",
            "        }\n",
            "    }"
        )).unwrap();
        let i_timeout = src.find(concat!("if candidate.is_empty() {\n        let mut suffix = String::new();")).unwrap();
        assert!(i_tail_set < i_restore && i_restore < i_timeout, "the restore sits right before the timeout branch");
    }

    #[test]
    fn media_preview_switches_to_an_asset_path_above_eight_megabytes() {
        // P8.39: <= 8 MB stays inline base64 (Blob URL), > 8 MB is handed out as an absolute
        // path for convertFileSrc — the 12.8 MB live clip used to be refused here.
        let dir = std::env::temp_dir().join(format!("musedesk-media-reply-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let small = dir.join("v-vt-1-1.mp4");
        std::fs::write(&small, b"mp4").unwrap();
        let len = std::fs::metadata(&small).unwrap().len();
        let small_reply = media_reply("v-vt-1-1.mp4", &small, len).unwrap();
        assert_eq!(small_reply["mime"], "video/mp4");
        assert_eq!(small_reply["bytes"], 3);
        assert_eq!(small_reply["base64"].as_str().map(|s| s.is_empty()), Some(false));
        assert!(small_reply.get("assetPath").is_none(), "a small clip must not need the asset protocol");

        // exactly at the cap is still inline; only one byte over switches to the asset path
        let at_cap = media_reply("v-vt-1-1.mp4", &small, MAX_MEDIA_BYTES).unwrap();
        assert!(at_cap.get("base64").is_some() && at_cap.get("assetPath").is_none());

        let big = dir.join("v-vt-2-1.mp4");
        let f = std::fs::File::create(&big).unwrap();
        f.set_len(MAX_MEDIA_BYTES + 1).unwrap();
        drop(f);
        let big_len = std::fs::metadata(&big).unwrap().len();
        let big_reply = media_reply("v-vt-2-1.mp4", &big, big_len).unwrap();
        assert_eq!(big_reply["name"], "v-vt-2-1.mp4");
        assert_eq!(big_reply["mime"], "video/mp4");
        assert_eq!(big_reply["bytes"], MAX_MEDIA_BYTES + 1);
        assert_eq!(big_reply["assetPath"], big.to_string_lossy().as_ref());
        assert!(
            big_reply.get("base64").is_none(),
            "a clip above the cap must not be read into base64 / IPC"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn asset_protocol_config_covers_media_previews() {
        // P8.39: the asset protocol only serves files inside the configured scope, so both halves
        // are pinned: the tauri `protocol-asset` feature (Cargo.toml) and the scope that lets the
        // webview read `<app data>/workspace/projects/<id>/artifacts/<name>`.
        let cargo = include_str!("../Cargo.toml");
        assert!(
            cargo.contains("\"protocol-asset\""),
            "tauri needs the `protocol-asset` feature or the `asset` scheme is never registered"
        );
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let asset = &conf["app"]["security"]["assetProtocol"];
        assert_eq!(asset["enable"], true);
        assert_eq!(
            asset["scope"],
            serde_json::json!(["$APPDATA/workspace/projects/*/artifacts/*"]),
            "the scope must cover the workspace artifacts directory and nothing wider"
        );
    }

}
