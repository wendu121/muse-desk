#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use musedesk_runtime::account::{Account, AccountDraft, AccountPatch};
use musedesk_runtime::accounts_store::{
    create_account as book_create_account, delete_account as book_delete_account,
    reorder_accounts as book_reorder_accounts, update_account as book_update_account, AccountBook,
    AccountStore,
};
use musedesk_runtime::hibernate::{choose_victims, hibernate_group_targets};
use musedesk_runtime::view_spec::{
    account_data_dir, account_label, stage_screen_rect, view_spec, LogicalRect,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, State, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};

mod bot_cmds;
mod theater_cmds;
mod video_site;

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

/// Screen-space logical rect of the stage measured from the main window's **client** origin
/// (`inner_position`), not its outer frame. A maximized main window has different invisible DWM
/// borders than a normal owned window (8 px vs 1 px on top), so an outer-origin formula put the
/// account webview 7 px above the stage when maximized; client-to-client lines up in both states.
pub(crate) fn screen_rect(app: &AppHandle, stage: LogicalRect) -> Result<LogicalRect, String> {
    let main = app
        .get_webview_window("main")
        .ok_or_else(|| "main window is missing".to_string())?;
    let inner = main.inner_position().map_err(|e| e.to_string())?;
    let scale = main.scale_factor().map_err(|e| e.to_string())?;
    Ok(stage_screen_rect((inner.x, inner.y), scale, stage))
}

/// Places `win` so that its client area lands exactly on `rect` (a screen rect in logical px, as
/// returned by `screen_rect`). Tauri's `set_position` moves the *outer* frame and `set_size` sets
/// the inner size, so the outer position is shifted by the window's own client offset
/// (`inner_position - outer_position`); works for normal and maximized owners alike.
pub(crate) fn apply_rect(win: &WebviewWindow, rect: LogicalRect) -> Result<(), String> {
    let scale = win.scale_factor().map_err(|e| e.to_string())?;
    let tx = (rect.x * scale).round() as i32;
    let ty = (rect.y * scale).round() as i32;
    let tw = (rect.width * scale).round().max(0.0) as u32;
    let th = (rect.height * scale).round().max(0.0) as u32;
    let outer = win.outer_position().map_err(|e| e.to_string())?;
    let inner = win.inner_position().map_err(|e| e.to_string())?;
    let (dx, dy) = (inner.x - outer.x, inner.y - outer.y);
    win.set_position(PhysicalPosition::new(tx - dx, ty - dy))
        .map_err(|e| e.to_string())?;
    win.set_size(PhysicalSize::new(tw, th))
        .map_err(|e| e.to_string())?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Popup routing (Electron parity: `viewManager.configurePopupRouting`)
//
// The site opens external pages — the 「设置 → 通用 → Meta 账户」 row (accounts center), OAuth /
// login hand-offs, help / legal links — with `window.open()` or `<a target="_blank">`. Both turn
// into a WebView2 `NewWindowRequested` event. wry only forwards it when the webview registered
// `with_new_window_req_handler`; **without** `on_new_window` it calls `args.SetHandled(true)`
// (wry-0.58.2 `webview2/mod.rs:897`), i.e. the request is swallowed and the click does nothing.
// Electron's `setWindowOpenHandler` allows the popup, which is why the same click works there.
//
// Mirror Electron: `mailto:` / `tel:` go to the OS handler and open no window; `http(s)` opens a
// real popup window that reuses the caller's WebView2 environment (`window_features(features)` on
// Windows) so the popup is in the same session / cookie jar as the account; auth-looking URLs get
// 540x720 and everything else 1120x780; a popup carries the same routing for nested popups.
// ---------------------------------------------------------------------------

static POPUP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NewWindowAction {
    /// hand the URL to the OS default handler, no window (`mailto:`, `tel:`)
    External,
    /// open an in-app popup window sharing the account session
    Window,
    /// refuse (javascript:, file:, data:, …)
    Deny,
}

fn classify_new_window(url: &tauri::Url) -> NewWindowAction {
    match url.scheme() {
        "mailto" | "tel" => NewWindowAction::External,
        "http" | "https" => NewWindowAction::Window,
        _ => NewWindowAction::Deny,
    }
}

/// Electron `isAuthLike` regex: `/oauth|login|signin|auth|accounts\.google|facebook|appleid|weixin|dingtalk|feishu/i`.
fn auth_like_popup(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    [
        "oauth",
        "login",
        "signin",
        "auth",
        "accounts.google",
        "facebook",
        "appleid",
        "weixin",
        "dingtalk",
        "feishu",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn popup_size(url: &str) -> (f64, f64) {
    if auth_like_popup(url) {
        (540.0, 720.0)
    } else {
        (1120.0, 780.0)
    }
}

/// Everything a popup needs: the app handle, the window that owns it, the account's webview
/// data directory and the account user agent. On Windows the popup's session comes from
/// `window_features(features)` (the caller's WebView2 environment); `data_directory` keeps the
/// same identity key as the account window and is the fallback when no environment is passed.
#[derive(Clone)]
struct PopupRoute {
    app: AppHandle,
    owner: String,
    data_dir: PathBuf,
    user_agent: Option<String>,
}

/// `shell.openExternal(url)` equivalent for `mailto:` / `tel:`. Calls `ShellExecuteW` directly:
/// no `cmd.exe` in between. A site-controlled URL such as `mailto:a@b.co?subject=x&body=y` must
/// never reach a shell (the earlier `cmd /C start "" <url>` form split at `&` and would run the
/// tail as a command). `ShellExecuteW` takes the URL as one wide string and parses no
/// metacharacters.
#[cfg(windows)]
fn open_external_url(url: &tauri::Url) {
    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(
            hwnd: *mut core::ffi::c_void,
            operation: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show_cmd: i32,
        ) -> *mut core::ffi::c_void;
    }
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }
    let verb = wide("open");
    let target = wide(url.as_str());
    // returns an HINSTANCE; > 32 means success, <= 32 is an error code (nothing to do on failure)
    let _ = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1, // SW_SHOWNORMAL
        )
    };
}

#[cfg(not(windows))]
fn open_external_url(url: &tauri::Url) {
    let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    let _ = std::process::Command::new(opener).arg(url.as_str()).spawn();
}

fn new_window_response(
    route: &PopupRoute,
    url: tauri::Url,
    features: tauri::webview::NewWindowFeatures,
) -> tauri::webview::NewWindowResponse<tauri::Wry> {
    match classify_new_window(&url) {
        NewWindowAction::External => {
            open_external_url(&url);
            tauri::webview::NewWindowResponse::Deny
        }
        NewWindowAction::Deny => tauri::webview::NewWindowResponse::Deny,
        NewWindowAction::Window => {
            let (width, height) = popup_size(url.as_str());
            let label = format!("popup-{}", POPUP_SEQ.fetch_add(1, Ordering::SeqCst));
            let mut builder =
                WebviewWindowBuilder::new(&route.app, &label, WebviewUrl::External(url.clone()))
                    // Windows: the popup MUST share the caller's WebView2 environment, and that
                    // is what carries the account's cookie jar / proxy into the popup. With an
                    // environment present wry skips `create_environment`, so `data_directory`
                    // below is a no-op for the popup (kept as the account-window identity key).
                    .window_features(features)
                    .data_directory(route.data_dir.clone())
                    .title(url.as_str())
                    .inner_size(width, height);
            if let Some(ua) = &route.user_agent {
                builder = builder.user_agent(ua);
            }
            if let Some(owner) = route.app.get_webview_window(&route.owner) {
                // owned window: stays above its owner and dies with it (Electron `parent`)
                builder = match builder.parent(&owner) {
                    Ok(owned) => owned,
                    Err(_) => return tauri::webview::NewWindowResponse::Deny,
                };
            }
            let nested = PopupRoute {
                app: route.app.clone(),
                owner: label,
                data_dir: route.data_dir.clone(),
                user_agent: route.user_agent.clone(),
            };
            builder = builder.on_new_window(move |next_url, next_features| {
                new_window_response(&nested, next_url, next_features)
            });
            match builder.build() {
                Ok(window) => tauri::webview::NewWindowResponse::Create { window },
                Err(_) => tauri::webview::NewWindowResponse::Deny,
            }
        }
    }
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
    let popup_route = PopupRoute {
        app: app.clone(),
        owner: "main".to_string(),
        data_dir: spec.data_dir.clone(),
        user_agent: spec.user_agent.clone(),
    };

    let mut builder = WebviewWindowBuilder::new(app, &spec.label, WebviewUrl::External(url))
        .title(&account.name)
        .decorations(false)
        .skip_taskbar(true)
        .visible(false)
        .inner_size(rect.width, rect.height)
        .position(rect.x, rect.y)
        .data_directory(spec.data_dir)
        .on_new_window(move |popup_url, features| {
            new_window_response(&popup_route, popup_url, features)
        });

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

    let built = builder.build().map_err(|e| e.to_string())?;
    // per-account zoom (Electron `webContents.setZoomFactor`): applied once the view exists;
    // a later change goes through `update_account` while the window is live.
    let _ = built.set_zoom(account.zoom_factor);
    Ok(built)
}

fn emit_snapshot(app: &AppHandle, snap: &StateSnapshot) {
    let _ = app.emit("state-changed", snap);
}

/// Glues every existing account webview window (visible or not) to the stage screen rect. Called
/// whenever the stage rect changes, so a non-active window left open behind the active one cannot
/// keep a stale position and poke out of the stage after the main window moves / resizes.
fn apply_stage_to_windows(app: &AppHandle, stage: LogicalRect) -> Result<(), String> {
    let rect = screen_rect(app, stage)?;
    for (label, win) in app.webview_windows() {
        if label.starts_with("acct-") {
            let _ = apply_rect(&win, rect);
        }
    }
    Ok(())
}

/// Hides all account windows except `keep` — the stage shows one account at a time; leaving older
/// windows shown stacks OS windows over the stage and lets a stale one peek out around the edges.
/// Used by both `activate_account` (user clicks an account) and `theater_cmds::activate_window`
/// (a bot step drives an account webview).
pub(crate) fn hide_other_account_windows(app: &AppHandle, keep: &str) {
    let keep_label = account_label(keep);
    for (label, win) in app.webview_windows() {
        if label.starts_with("acct-") && label != keep_label {
            let _ = win.hide();
        }
    }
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
async fn update_account(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    patch: AccountPatch,
) -> Result<StateSnapshot, String> {
    // Validate on a clone of the book: nothing is written until the live webview accepts the
    // change (or there is no window at all).
    let (old, new, spec_restart, had_window, next_book) = {
        let inner = state.inner.lock().map_err(|_| lock_err())?;
        let old = inner
            .book
            .accounts
            .iter()
            .find(|a| a.id == id)
            .cloned()
            .ok_or_else(|| format!("unknown account: {id}"))?;
        let mut next = inner.book.clone();
        book_update_account(&mut next, &id, patch)?;
        let new = next
            .accounts
            .iter()
            .find(|a| a.id == id)
            .cloned()
            .ok_or_else(|| format!("unknown account: {id}"))?;
        // UA + proxy are fixed when the WebView2 environment is built, so changing either drops
        // the live window (it wakes with the new spec); url + zoom can be applied in place.
        let spec_restart = old.user_agent_mode != new.user_agent_mode
            || old.custom_user_agent != new.custom_user_agent
            || old.proxy_url != new.proxy_url;
        let had_window = app.get_webview_window(&account_label(&id)).is_some();
        (old, new, spec_restart, had_window, next)
    };

    // A failed close aborts the patch instead of recording a dormant account whose window would
    // still run the old UA / proxy.
    if spec_restart && had_window {
        if let Some(win) = app.get_webview_window(&account_label(&id)) {
            win.close()
                .map_err(|e| format!("close account window: {e}"))?;
        }
    }

    let snap = {
        let mut inner = state.inner.lock().map_err(|_| lock_err())?;
        inner.book = next_book;
        if spec_restart && had_window {
            inner.hibernated.insert(id.clone());
            if inner.book.settings.active_account_id.as_deref() == Some(id.as_str()) {
                inner.book.settings.active_account_id = None;
            }
        }
        state.store.save(&inner.book).map_err(|e| e.to_string())?;
        snapshot_of(&inner)
    };

    if !spec_restart {
        if let Some(win) = app.get_webview_window(&account_label(&id)) {
            if old.url != new.url {
                if let Ok(url) = tauri::Url::parse(&new.url) {
                    let _ = win.navigate(url);
                }
            }
            if (old.zoom_factor - new.zoom_factor).abs() > f64::EPSILON {
                let _ = win.set_zoom(new.zoom_factor);
            }
        }
    }
    emit_snapshot(&app, &snap);
    Ok(snap)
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

/// Reorders the sidebar cards (drag & drop): persisted and returned as a fresh snapshot.
#[tauri::command]
fn reorder_accounts(
    state: State<'_, AppState>,
    ordered_ids: Vec<String>,
) -> Result<StateSnapshot, String> {
    let mut inner = state.inner.lock().map_err(|_| lock_err())?;
    book_reorder_accounts(&mut inner.book, &ordered_ids);
    state.store.save(&inner.book).map_err(|e| e.to_string())?;
    Ok(snapshot_of(&inner))
}

#[tauri::command]
async fn activate_account(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    // P8.47: the chat tab binds an account without putting its webview on stage (the native
    // chat window covers the stage there) -> `show: Some(false)` creates / positions the
    // window only, so the page never flashes over the chat panel nor steals focus.
    show: Option<bool>,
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
    hide_other_account_windows(&app, &id);
    if show.unwrap_or(true) {
        win.show().map_err(|e| e.to_string())?;
        let _ = win.set_focus();
    }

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

/// Reloads the account's live webview in place (context-menu 「刷新当前账号」; Electron
/// `viewManager.reload`). A hibernated / never-opened account has no window to reload.
#[tauri::command]
fn reload_account(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<(), String> {
    let known = {
        let inner = state.inner.lock().map_err(|_| lock_err())?;
        inner.book.accounts.iter().any(|a| a.id == id)
    };
    if !known {
        return Err(format!("unknown account: {id}"));
    }
    let win = app
        .get_webview_window(&account_label(&id))
        .ok_or_else(|| format!("account window is not open: {id}"))?;
    win.eval("window.location.reload()").map_err(|e| e.to_string())
}

/// Clears one account's session data (context-menu 「清除此账号登录缓存…」; mirrors Electron
/// `clearAccountSession`): closes its live window, marks the account dormant (clearing the
/// active pointer if it pointed here) and deletes the isolated WebView2 profile dir so the next
/// wake starts signed out without affecting other accounts.
#[tauri::command]
async fn clear_account_data(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<StateSnapshot, String> {
    let known = {
        let inner = state.inner.lock().map_err(|_| lock_err())?;
        inner.book.accounts.iter().any(|a| a.id == id)
    };
    if !known {
        return Err(format!("unknown account: {id}"));
    }
    if let Some(win) = app.get_webview_window(&account_label(&id)) {
        win.close().map_err(|e| format!("close account window: {e}"))?;
    }
    let (snap, dir) = {
        let mut inner = state.inner.lock().map_err(|_| lock_err())?;
        inner.hibernated.insert(id.clone());
        if inner.book.settings.active_account_id.as_deref() == Some(id.as_str()) {
            inner.book.settings.active_account_id = None;
        }
        state.store.save(&inner.book).map_err(|e| e.to_string())?;
        (
            snapshot_of(&inner),
            account_data_dir(&state.app_data_dir, &id),
        )
    };
    emit_snapshot(&app, &snap);
    // close() is handled on the event loop; the WebView2 profile can stay locked for a moment
    // after it returns, so retry the delete briefly without blocking the runtime thread.
    let mut last_err = None;
    for attempt in 0..20 {
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => {
                last_err = None;
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                last_err = None;
                break;
            }
            Err(e) => {
                last_err = Some(e);
                if attempt < 19 {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }
    }
    match last_err {
        Some(e) => Err(format!("clear account data: {e}")),
        None => Ok(snap),
    }
}

/// Hibernates inactive, unpinned accounts of one group (the group filter strip's moon button;
/// an empty group targets ungrouped accounts — same rules as Electron `hibernateGroup`).
#[tauri::command]
async fn hibernate_group(
    app: AppHandle,
    state: State<'_, AppState>,
    group: String,
) -> Result<StateSnapshot, String> {
    let (snap, victims) = {
        let mut inner = state.inner.lock().map_err(|_| lock_err())?;
        let active = inner.book.settings.active_account_id.clone();
        let victims = hibernate_group_targets(
            &inner.book.accounts,
            &inner.hibernated,
            active.as_deref(),
            &group,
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
            if visible && Some(id.as_str()) == active.as_deref() {
                let _ = win.show();
                let _ = win.set_focus();
            } else {
                let _ = win.hide();
            }
        }
    }
    Ok(())
}

/// Generation of the latest `stage_set_bounds`; an older `settle_stage` task bails out as soon as
/// a newer call arrives (dragging the window fires Moved → reportStage at ~60 Hz — without this
/// every frame would leave its own 3-tick retry task behind).
static LAYOUT_GEN: AtomicU64 = AtomicU64::new(0);

/// Re-applies the latest stage rect a couple of frames later: during a maximize / restore
/// transition Windows settles the main window a few frames after `WM_SIZE`, and one account
/// window (usually a hidden one) could keep a transitional position or size from that frame.
/// Retries (120 / 360 / 720 ms *intervals*, i.e. +120 / +480 / +1200 ms) read the latest stored
/// stage + the main window's current client origin, and stop early once `gen` is stale.
async fn settle_stage(app: AppHandle, gen: u64) {
    for ms in [120u64, 360, 720] {
        tokio::time::sleep(Duration::from_millis(ms)).await;
        if LAYOUT_GEN.load(Ordering::SeqCst) != gen {
            return;
        }
        let stage = {
            let st = app.state::<AppState>();
            let inner = match st.inner.lock() {
                Ok(g) => g,
                Err(_) => return,
            };
            inner.stage
        };
        let _ = apply_stage_to_windows(&app, stage);
    }
}

/// Called by the frontend whenever the stage area (in main-window logical px) changes.
#[tauri::command]
async fn stage_set_bounds(
    app: AppHandle,
    state: State<'_, AppState>,
    rect: LogicalRect,
) -> Result<(), String> {
    {
        let mut inner = state.inner.lock().map_err(|_| lock_err())?;
        inner.stage = rect;
    }
    apply_stage_to_windows(&app, rect)?;
    let gen = LAYOUT_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let handle = app.clone();
    tauri::async_runtime::spawn(settle_stage(handle, gen));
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
            reorder_accounts,
            activate_account,
            hibernate_account,
            hibernate_inactive,
            hibernate_group,
            reload_account,
            clear_account_data,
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
            bot_cmds::delete_project,
            bot_cmds::graph_catalog,
            bot_cmds::project_events,
            bot_cmds::project_graph_state,
            bot_cmds::project_artifacts,
            bot_cmds::project_artifact_text,
            bot_cmds::project_artifact_media,
            bot_cmds::project_start,
            bot_cmds::project_resume,
            bot_cmds::project_pause,
            bot_cmds::project_cancel,
            bot_cmds::project_human_decision
        ])
        .run(tauri::generate_context!())
        .expect("error while running MuseDesk desktop shell");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> tauri::Url {
        tauri::Url::parse(s).unwrap()
    }

    #[test]
    fn new_window_scheme_routing_matches_electron() {
        // Electron `setWindowOpenHandler`: mailto:/tel: -> shell.openExternal, deny the window
        assert_eq!(classify_new_window(&u("mailto:a@b.co")), NewWindowAction::External);
        assert_eq!(classify_new_window(&u("tel:+8613800000000")), NewWindowAction::External);
        // http(s) -> popup window
        assert_eq!(
            classify_new_window(&u("https://accountscenter.meta.com/")),
            NewWindowAction::Window
        );
        assert_eq!(classify_new_window(&u("http://example.com/")), NewWindowAction::Window);
        // everything else is refused instead of silently swallowed
        assert_eq!(classify_new_window(&u("javascript:alert(1)")), NewWindowAction::Deny);
        assert_eq!(classify_new_window(&u("file:///C:/x.txt")), NewWindowAction::Deny);
    }

    #[test]
    fn popup_sizes_mirror_electron() {
        // isAuthLike regex -> 540x720, everything else -> 1120x780
        assert_eq!(popup_size("https://accountscenter.meta.com/"), (1120.0, 780.0));
        assert_eq!(popup_size("https://muse.ai/login"), (540.0, 720.0));
        assert_eq!(popup_size("https://accounts.google.com/o/oauth2/auth"), (540.0, 720.0));
        assert_eq!(popup_size("https://m.weixin.qq.com/x"), (540.0, 720.0));
        assert!(auth_like_popup("https://www.facebook.com/v19.0/dialog/oauth"));
        assert!(!auth_like_popup("https://accountscenter.meta.com/"));
    }

    #[test]
    fn account_window_registers_new_window_handler() {
        // Only the production half of the file counts: the assertions below quote these tokens
        // as string literals, and include_str! would otherwise match the literals inside this
        // very test module (measured 2026-12-23: with the whole file the guard could not fail).
        let src = include_str!("main.rs");
        let src = match src.find("#[cfg(test)]") {
            Some(i) => &src[..i],
            None => src,
        };
        // the account webview must register the handler; wry's default without it is
        // `args.SetHandled(true)` (request swallowed -> the click does nothing)
        assert!(src.contains(".on_new_window(move |popup_url, features|"));
        assert!(src.contains("NewWindowResponse::Create { window }"));
        // the popup must reuse the caller's WebView2 environment (same session/cookies)
        assert!(src.contains(".window_features(features)"));
        // nested window.open inside a popup routes the same way
        assert!(src.contains("builder.on_new_window(move |next_url, next_features|"));
        // mailto:/tel: must go straight to ShellExecuteW, never through cmd.exe (a site URL
        // with `&` in it would otherwise run the tail as a command)
        assert!(src.contains("ShellExecuteW"));
        assert!(!src.contains("Command::new(\"cmd\")"));
    }
}
