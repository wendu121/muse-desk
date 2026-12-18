#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use musedesk_runtime::account::{Account, AccountDraft, AccountPatch};
use musedesk_runtime::accounts_store::{
    create_account as book_create_account, delete_account as book_delete_account,
    update_account as book_update_account, AccountBook, AccountStore,
};
use musedesk_runtime::hibernate::choose_victims;
use musedesk_runtime::view_spec::{account_label, stage_screen_rect, view_spec, LogicalRect};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, State, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};

mod bot_cmds;
mod theater_cmds;

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub(crate) struct Inner {
    pub(crate) book: AccountBook,
    /// Accounts whose webview has been destroyed (session stays on disk in their data_directory).
    pub(crate) hibernated: BTreeSet<String>,
    pub(crate) last_active: BTreeMap<String, i64>,
    /// Stage rect in main-window logical px (reported by the frontend ResizeObserver).
    pub(crate) stage: LogicalRect,
}

pub(crate) struct AppState {
    pub(crate) store: AccountStore,
    pub(crate) app_data_dir: PathBuf,
    pub(crate) inner: Mutex<Inner>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct StateSnapshot {
    accounts: Vec<Account>,
    active_account_id: Option<String>,
    hibernated: Vec<String>,
    max_active_accounts: usize,
}

fn snapshot_of(inner: &Inner) -> StateSnapshot {
    StateSnapshot {
        accounts: inner.book.accounts.clone(),
        active_account_id: inner.book.settings.active_account_id.clone(),
        hibernated: inner.hibernated.iter().cloned().collect(),
        max_active_accounts: inner.book.settings.max_active_accounts,
    }
}

pub(crate) fn lock_err() -> String {
    "state mutex poisoned".to_string()
}

/// Screen-space logical rect for the stage area, derived from the frameless main window's
/// physical outer origin and scale factor.
pub(crate) fn screen_rect(app: &AppHandle, stage: LogicalRect) -> Result<LogicalRect, String> {
    let main = app
        .get_webview_window("main")
        .ok_or_else(|| "main window is missing".to_string())?;
    let outer = main.outer_position().map_err(|e| e.to_string())?;
    let scale = main.scale_factor().map_err(|e| e.to_string())?;
    Ok(stage_screen_rect((outer.x, outer.y), scale, stage))
}

pub(crate) fn apply_rect(win: &WebviewWindow, rect: LogicalRect) -> Result<(), String> {
    win.set_position(LogicalPosition::new(rect.x, rect.y))
        .map_err(|e| e.to_string())?;
    win.set_size(LogicalSize::new(rect.width, rect.height))
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Builds (or returns) the isolated webview window for one account.
///
/// Isolation: `data_directory` = `<appData>/accounts/<accountId>` (Electron `persist:muse-acct-<id>`
/// equivalent), optional `user_agent`, optional `proxy_url`, owned by the main window,
/// frameless, hidden until placed on the stage.
pub(crate) fn ensure_account_window(
    app: &AppHandle,
    app_data_dir: &Path,
    account: &Account,
    stage: LogicalRect,
) -> Result<WebviewWindow, String> {
    let label = account_label(&account.id);
    if let Some(existing) = app.get_webview_window(&label) {
        return Ok(existing);
    }

    let spec = view_spec(account, app_data_dir)?;
    let url = tauri::Url::parse(&spec.url).map_err(|e| format!("invalid account url: {e}"))?;
    let rect = screen_rect(app, stage)?;

    let mut builder = WebviewWindowBuilder::new(app, &spec.label, WebviewUrl::External(url))
        .title(&account.name)
        .decorations(false)
        .skip_taskbar(true)
        .visible(false)
        .inner_size(rect.width, rect.height)
        .position(rect.x, rect.y)
        .data_directory(spec.data_dir);

    if let Some(ua) = &spec.user_agent {
        builder = builder.user_agent(ua);
    }
    if let Some(proxy) = &spec.proxy_url {
        let proxy_url = tauri::Url::parse(proxy).map_err(|e| format!("invalid proxy url: {e}"))?;
        builder = builder.proxy_url(proxy_url);
    }
    if let Some(main) = app.get_webview_window("main") {
        builder = builder.parent(&main).map_err(|e| e.to_string())?;
    }

    builder.build().map_err(|e| e.to_string())
}

fn emit_snapshot(app: &AppHandle, snap: &StateSnapshot) {
    let _ = app.emit("state-changed", snap);
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

#[tauri::command]
fn get_state(state: State<'_, AppState>) -> Result<StateSnapshot, String> {
    let inner = state.inner.lock().map_err(|_| lock_err())?;
    Ok(snapshot_of(&inner))
}

#[tauri::command]
fn create_account(
    state: State<'_, AppState>,
    draft: AccountDraft,
) -> Result<StateSnapshot, String> {
    let mut inner = state.inner.lock().map_err(|_| lock_err())?;
    book_create_account(&mut inner.book, draft, now_ms())?;
    state.store.save(&inner.book).map_err(|e| e.to_string())?;
    Ok(snapshot_of(&inner))
}

#[tauri::command]
fn update_account(
    state: State<'_, AppState>,
    id: String,
    patch: AccountPatch,
) -> Result<StateSnapshot, String> {
    let mut inner = state.inner.lock().map_err(|_| lock_err())?;
    book_update_account(&mut inner.book, &id, patch)?;
    state.store.save(&inner.book).map_err(|e| e.to_string())?;
    Ok(snapshot_of(&inner))
}

#[tauri::command]
async fn delete_account(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<StateSnapshot, String> {
    {
        let mut inner = state.inner.lock().map_err(|_| lock_err())?;
        if !book_delete_account(&mut inner.book, &id) {
            return Err(format!("unknown account: {id}"));
        }
        inner.hibernated.remove(&id);
        state.store.save(&inner.book).map_err(|e| e.to_string())?;
    }
    if let Some(win) = app.get_webview_window(&account_label(&id)) {
        let _ = win.close();
    }
    let snap = {
        let inner = state.inner.lock().map_err(|_| lock_err())?;
        snapshot_of(&inner)
    };
    emit_snapshot(&app, &snap);
    Ok(snap)
}

#[tauri::command]
async fn activate_account(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<StateSnapshot, String> {
    let (account, stage, max_active, live_ids) = {
        let inner = state.inner.lock().map_err(|_| lock_err())?;
        let account = inner
            .book
            .accounts
            .iter()
            .find(|a| a.id == id)
            .cloned()
            .ok_or_else(|| format!("unknown account: {id}"))?;
        let live_ids: Vec<String> = inner
            .book
            .accounts
            .iter()
            .filter(|a| !inner.hibernated.contains(&a.id))
            .map(|a| a.id.clone())
            .collect();
        (
            account,
            inner.stage,
            inner.book.settings.max_active_accounts,
            live_ids,
        )
    };

    let win = ensure_account_window(&app, &state.app_data_dir, &account, stage)?;
    apply_rect(&win, screen_rect(&app, stage)?)?;
    win.show().map_err(|e| e.to_string())?;
    let _ = win.set_focus();

    let (snap, victims) = {
        let mut inner = state.inner.lock().map_err(|_| lock_err())?;
        inner.hibernated.remove(&id);
        inner.book.settings.active_account_id = Some(id.clone());
        inner.last_active.insert(id.clone(), now_ms());

        let mut live_now = live_ids;
        if !live_now.contains(&id) {
            live_now.push(id.clone());
        }
        let victims = choose_victims(
            &inner.book.accounts,
            &inner.last_active,
            &live_now,
            Some(&id),
            max_active,
        );
        for v in &victims {
            inner.hibernated.insert(v.clone());
        }
        state.store.save(&inner.book).map_err(|e| e.to_string())?;
        (snapshot_of(&inner), victims)
    };

    for v in &victims {
        if let Some(w) = app.get_webview_window(&account_label(v)) {
            let _ = w.close();
        }
    }

    emit_snapshot(&app, &snap);
    Ok(snap)
}

#[tauri::command]
async fn hibernate_account(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<StateSnapshot, String> {
    if let Some(win) = app.get_webview_window(&account_label(&id)) {
        let _ = win.close();
    }
    let snap = {
        let mut inner = state.inner.lock().map_err(|_| lock_err())?;
        inner.hibernated.insert(id.clone());
        if inner.book.settings.active_account_id.as_deref() == Some(id.as_str()) {
            inner.book.settings.active_account_id = None;
        }
        state.store.save(&inner.book).map_err(|e| e.to_string())?;
        snapshot_of(&inner)
    };
    emit_snapshot(&app, &snap);
    Ok(snap)
}

#[tauri::command]
async fn hibernate_inactive(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<StateSnapshot, String> {
    let (snap, victims) = {
        let mut inner = state.inner.lock().map_err(|_| lock_err())?;
        let active = inner.book.settings.active_account_id.clone();
        let victims: Vec<String> = inner
            .book
            .accounts
            .iter()
            .filter(|a| !inner.hibernated.contains(&a.id))
            .filter(|a| !a.pinned)
            .filter(|a| Some(a.id.as_str()) != active.as_deref())
            .map(|a| a.id.clone())
            .collect();
        for v in &victims {
            inner.hibernated.insert(v.clone());
        }
        state.store.save(&inner.book).map_err(|e| e.to_string())?;
        (snapshot_of(&inner), victims)
    };
    for v in &victims {
        if let Some(w) = app.get_webview_window(&account_label(v)) {
            let _ = w.close();
        }
    }
    emit_snapshot(&app, &snap);
    Ok(snap)
}

/// Shows / hides the account webviews without destroying them (used when the stage switches to
/// the workbench view: the account windows are separate OS windows laid over the stage rect).
#[tauri::command]
fn accounts_set_visible(
    app: AppHandle,
    state: State<'_, AppState>,
    visible: bool,
) -> Result<(), String> {
    let (ids, active) = {
        let inner = state.inner.lock().map_err(|_| lock_err())?;
        (
            inner
                .book
                .accounts
                .iter()
                .map(|a| a.id.clone())
                .collect::<Vec<_>>(),
            inner.book.settings.active_account_id.clone(),
        )
    };
    for id in ids {
        if let Some(win) = app.get_webview_window(&account_label(&id)) {
            if visible {
                if Some(id.as_str()) == active.as_deref() {
                    let _ = win.show();
                }
            } else {
                let _ = win.hide();
            }
        }
    }
    Ok(())
}

/// Called by the frontend whenever the stage area (in main-window logical px) changes.
#[tauri::command]
async fn stage_set_bounds(
    app: AppHandle,
    state: State<'_, AppState>,
    rect: LogicalRect,
) -> Result<(), String> {
    let (active, stage) = {
        let mut inner = state.inner.lock().map_err(|_| lock_err())?;
        inner.stage = rect;
        (inner.book.settings.active_account_id.clone(), rect)
    };
    if let Some(active_id) = active {
        if let Some(win) = app.get_webview_window(&account_label(&active_id)) {
            apply_rect(&win, screen_rect(&app, stage)?)?;
        }
    }
    Ok(())
}

#[tauri::command]
fn window_minimize(app: AppHandle) -> Result<(), String> {
    if let Some(main) = app.get_webview_window("main") {
        main.minimize().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
fn window_toggle_maximize(app: AppHandle) -> Result<(), String> {
    if let Some(main) = app.get_webview_window("main") {
        if main.is_maximized().map_err(|e| e.to_string())? {
            main.unmaximize().map_err(|e| e.to_string())?;
        } else {
            main.maximize().map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[tauri::command]
fn window_close(app: AppHandle) -> Result<(), String> {
    if let Some(main) = app.get_webview_window("main") {
        main.close().map_err(|e| e.to_string())?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Entry
// ---------------------------------------------------------------------------

fn main() {
    tauri::Builder::default()
        .setup(|app| {
            let data_dir = app
                .path()
                .app_data_dir()
                .map_err(|e| e.to_string())?;
            let store = AccountStore::new(data_dir.join("accounts.json"));
            let book = store.load().unwrap_or_default();

            app.manage(AppState {
                store,
                app_data_dir: data_dir,
                inner: Mutex::new(Inner {
                    book,
                    hibernated: BTreeSet::new(),
                    last_active: BTreeMap::new(),
                    stage: LogicalRect::new(0.0, 0.0, 900.0, 640.0),
                }),
            });

            // Keep account webviews glued to the stage when the main window moves / resizes.
            if let Some(main) = app.get_webview_window("main") {
                let handle = app.handle().clone();
                main.on_window_event(move |event| match event {
                    tauri::WindowEvent::Moved(_)
                    | tauri::WindowEvent::Resized(_)
                    | tauri::WindowEvent::ScaleFactorChanged { .. } => {
                        let _ = handle.emit("stage-relayout", ());
                    }
                    _ => {}
                });
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_state,
            create_account,
            update_account,
            delete_account,
            activate_account,
            hibernate_account,
            hibernate_inactive,
            accounts_set_visible,
            stage_set_bounds,
            window_minimize,
            window_toggle_maximize,
            window_close,
            theater_cmds::theater_extract_reply,
            theater_cmds::theater_wait_composer,
            theater_cmds::theater_inject_message,
            theater_cmds::theater_new_side_chat,
            theater_cmds::theater_extract_conversation,
            theater_cmds::broadcast_prompt,
            theater_cmds::handoff_conversation,
            bot_cmds::list_bots,
            bot_cmds::create_bot,
            bot_cmds::update_bot,
            bot_cmds::delete_bot,
            bot_cmds::list_projects,
            bot_cmds::create_project,
            bot_cmds::update_project,
            bot_cmds::get_project,
            bot_cmds::graph_catalog,
            bot_cmds::project_events,
            bot_cmds::project_graph_state,
            bot_cmds::project_artifacts,
            bot_cmds::project_artifact_text,
            bot_cmds::project_start,
            bot_cmds::project_resume,
            bot_cmds::project_pause,
            bot_cmds::project_cancel,
            bot_cmds::project_human_decision
        ])
        .run(tauri::generate_context!())
        .expect("error while running MuseDesk desktop shell");
}
