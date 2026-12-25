#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use musedesk_runtime::account::{Account, AccountDraft, AccountPatch};
use musedesk_runtime::accounts_store::{
    create_account as book_create_account, delete_account as book_delete_account,
    reorder_accounts as book_reorder_accounts, update_account as book_update_account, AccountBook,
    AccountStore,
};
use musedesk_runtime::hibernate::{choose_victims, hibernate_group_targets};
use musedesk_runtime::view_spec::{account_data_dir, account_label, view_spec, LogicalRect};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, Position, Rect, Size, State, Webview,
    WebviewUrl, WebviewWindowBuilder,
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

/// Places an account webview on the stage. The view is a **child of the main window**
/// (`Window::add_child`), so `rect` is already in main-window logical px — the same numbers the
/// frontend reports from `#stage.getBoundingClientRect()` — and no screen/window-origin
/// arithmetic is needed: Windows moves the child HWND with its parent, and the parent's client
/// origin cancels out of both sides of the old `inner_position` formula.
pub(crate) fn apply_view_rect(view: &Webview, rect: LogicalRect) -> Result<(), String> {
    view.set_bounds(Rect {
        position: Position::Logical(LogicalPosition::new(rect.x, rect.y)),
        size: Size::Logical(LogicalSize::new(rect.width, rect.height)),
    })
    .map_err(|e| e.to_string())
}

/// Answers a WebView2 permission request in-process.
///
/// Without a handler WebView2 paints its own 「<origin> 想要…」 bubble over the top of the
/// webview. That bubble is browser UI, not DOM: no CSS can hide it and the app's own titlebar
/// cannot cover it (measured 2026-12-23: a 448x38 white strip reading `tauri.localhost …` sat
/// on top of `header.titlebar`, and the repo contains no such string). Answering the request
/// here means the browser never has to ask, so the bubble is never drawn.
///
/// Allow-list = what a chat client legitimately needs and Electron granted by default
/// (Electron's `setPermissionRequestHandler` is unset -> most permissions are granted);
/// everything else — geolocation, display capture, midi, sensors, local fonts, window
/// management, file system access, … — is denied.
pub(crate) fn permission_response(
    kind: tauri::webview::PermissionKind,
) -> tauri::webview::PermissionResponse {
    use tauri::webview::{PermissionKind as K, PermissionResponse as R};
    match kind {
        K::Microphone
        | K::Camera
        | K::Notifications
        | K::ClipboardRead
        | K::Autoplay
        | K::AutomaticDownloads => R::Allow,
        _ => R::Deny,
    }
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
        // rev67w15: `window.open('about:blank', '_blank')` then `w.location = authUrl` is how the
        // Muse connector / OAuth hand-off opens its popup — the click handler has to open the
        // window synchronously, the URL arrives a moment later. Denying about:blank makes
        // `window.open` return null and the site shows 「无法打开连接页面。请允许弹窗并重试。」.
        // Electron's setWindowOpenHandler allows it too; only the exact blank document passes
        // (`about:srcdoc`, `about:blank#x` … stay refused).
        "about" if url.as_str() == "about:blank" => NewWindowAction::Window,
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
    // an about:blank popup is the pre-navigation stub of an auth hand-off
    // (`window.open('about:blank', '_blank')` then `w.location = authUrl`), so size it like one
    if auth_like_popup(url) || url == "about:blank" {
        (540.0, 720.0)
    } else {
        (1120.0, 780.0)
    }
}

/// The popup's inner size: the page's own `window.open(url, name, 'width=…,height=…')` wins when
/// it gives a usable size (Electron honours the features too); otherwise the Electron sizes from
/// `popup_size`. A non-positive request (`0x0`, or a `width=` without a `height=`) falls back
/// instead of creating a zero-size window; any positive pair is honoured as-is, like Electron.
fn popup_dimensions(url: &str, requested: Option<tauri::LogicalSize<f64>>) -> (f64, f64) {
    match requested {
        Some(size) if size.width > 0.0 && size.height > 0.0 => (size.width, size.height),
        _ => popup_size(url),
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

// ---------------------------------------------------------------------------
// Downloads (Electron parity: `viewManager.ts` `ses.on('will-download')`)
//
// Electron leaves the save path unset, so Chromium asks with a Save-As dialog for every download
// and then reports progress to the window. MuseDesk registered no `on_download`, so wry kept its
// **default** started handler — `download_started_handler: Some(Box::new(|_, _| true))`
// (`wry-0.58.2/src/lib.rs:869`, reached through `new_with_web_context` at :922; tauri only
// overwrites it when `on_download` is registered, `tauri-runtime-wry/src/lib.rs:4743`). Returning
// `true` with the untouched suggestion makes wry call `SetResultFilePath(Downloads\<name>)` +
// `SetHandled(true)` (`wry-0.58.2/src/webview2/mod.rs:974-977`), which is what suppresses
// WebView2's own dialog: the file landed in `Downloads` silently. Measured 2026-12-25: 「更多选项
// → 下载为 Markdown 文件」 wrote `C:\Users\sfkj\Downloads\laobing-freestyle.md` (2969 B) while
// the page showed nothing, which is why the file output looked like it could not be downloaded.
//
// `DownloadEvent::Requested` now asks for the target (pre-filled with WebView2's own suggestion,
// i.e. `Downloads\<name>`, so the page's `a.download` name survives); `false` cancels the download
// when the dialog is dismissed (wry then calls `SetCancel(true)`), `true` hands our path to
// `SetResultFilePath` + `SetHandled(true)`. `Finished` shows a toast *inside the page that
// started the download* (`Webview::eval`): the account page is a child webview laid over
// `#stage`, so a toast in the shell document sits behind it.
// ---------------------------------------------------------------------------

struct DownloadFinished {
    path: Option<String>,
    success: bool,
}

/// Set when the Save-As dialog was dismissed: wry then calls `SetCancel(true)` and WebView2
/// reports `Finished { success: false }` for a download the user chose not to make. That is not
/// a failure, so `Finished` stays quiet for it. Cleared on the next `Requested`.
///
/// Process-global: a second download starting while the first dialog is still open clears the
/// flag, so the worst case is a spurious or missing toast for the other download — never a wrong
/// path and never a write that should not happen (`*destination` and the `false` return are
/// per-call values).
static DOWNLOAD_CANCELLED: AtomicBool = AtomicBool::new(false);

/// A JS string literal for text that may hold `\` or `"` (a Windows path, a file name).
fn js_string_literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The toast a finished download shows in the page that started it: `已保存 <path>` when the file
/// reached disk, `下载完成` when WebView2 reported no path, `下载失败` otherwise. One fixed pill
/// (`#musedesk-download-toast`, bottom centre, top z-index); a second download reuses it, and it
/// removes itself after 6 s. `Webview::eval` runs in the page's main world (WebView2
/// `ExecuteScript`), so the page's CSP neither blocks the script nor `style.cssText`.
fn download_toast_script(done: &DownloadFinished) -> String {
    let text = match (&done.path, done.success) {
        (_, false) => "下载失败".to_string(),
        (Some(path), true) => format!("已保存 {path}"),
        (None, true) => "下载完成".to_string(),
    };
    format!(
        r#"(() => {{
  const id = "musedesk-download-toast";
  const text = {text};
  let el = document.getElementById(id);
  if (!el) {{
    el = document.createElement("div");
    el.id = id;
    el.style.cssText = "position:fixed;left:50%;bottom:24px;transform:translateX(-50%);z-index:2147483647;max-width:min(720px,80vw);padding:9px 16px;border-radius:999px;background:#23251d;color:#f6f5ef;font:12.5px/1.4 system-ui,sans-serif;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;box-shadow:0 10px 24px rgba(35,37,29,.22);pointer-events:none;";
    (document.body || document.documentElement).appendChild(el);
  }}
  el.textContent = text;
  clearTimeout(window.__musedeskDownloadToastTimer);
  window.__musedeskDownloadToastTimer = setTimeout(() => el.remove(), 6000);
}})();"#,
        text = js_string_literal(&text)
    )
}

/// The name the Save-As dialog starts with: WebView2's own suggestion when it carries a file
/// name, else the last URL segment (never a blob: UUID), else `download`.
fn download_file_name(destination: &Path, url: &tauri::Url) -> String {
    if let Some(name) = destination.file_name().and_then(|n| n.to_str()) {
        let name = name.trim();
        if !name.is_empty() {
            return name.to_string();
        }
    }
    if url.scheme() != "blob" {
        if let Some(seg) = url.path_segments().and_then(|mut s| s.next_back()) {
            let seg = seg.trim();
            if !seg.is_empty() {
                return seg.to_string();
            }
        }
    }
    "download".to_string()
}

/// Where the Save-As dialog opens: WebView2's suggestion when it has a file name, otherwise
/// `%USERPROFILE%\Downloads\<name>` on Windows and `%TEMP%\<name>` (still absolute) elsewhere.
fn download_suggested_path(destination: &Path, url: &tauri::Url) -> PathBuf {
    if destination.file_name().is_some() {
        return destination.to_path_buf();
    }
    let name = download_file_name(destination, url);
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        if !profile.is_empty() {
            let dir = PathBuf::from(profile).join("Downloads");
            if dir.is_dir() {
                return dir.join(name);
            }
        }
    }
    // no %USERPROFILE% (Linux / macOS): `destination` must be absolute, so use the temp dir
    std::env::temp_dir().join(name)
}

/// The window the Save-As dialog is modal to (`None` = unowned). The owner is resolved with
/// `get_window`, the same way popup ownership is: `get_webview_window("main")` stops resolving
/// as soon as an account child webview lives on `main`.
#[cfg(windows)]
fn owner_hwnd(app: &AppHandle, label: &str) -> Option<isize> {
    app.get_window(label)
        .and_then(|w| w.hwnd().ok())
        .map(|h| h.0 as isize)
}

#[cfg(not(windows))]
fn owner_hwnd(_app: &AppHandle, _label: &str) -> Option<isize> {
    None
}

/// The native Save-As dialog (`comdlg32!GetSaveFileNameW`) — the same dialog Electron's
/// `will-download` shows when no save path is set. `None` = dismissed: the caller returns `false`
/// so wry calls `SetCancel(true)` and nothing is written.
#[cfg(windows)]
fn pick_save_path(owner: Option<isize>, suggested: &Path) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStrExt;
    // OPENFILENAMEW (commdlg.h); `#[repr(C)]` reproduces the x86/x64 padding.
    #[repr(C)]
    struct OpenFileNameW {
        l_struct_size: u32,
        hwnd_owner: *mut core::ffi::c_void,
        h_instance: *mut core::ffi::c_void,
        lpstr_filter: *const u16,
        lpstr_custom_filter: *mut u16,
        n_max_cust_filter: u32,
        n_filter_index: u32,
        lpstr_file: *mut u16,
        n_max_file: u32,
        lpstr_file_title: *mut u16,
        n_max_file_title: u32,
        lpstr_initial_dir: *const u16,
        lpstr_title: *const u16,
        flags: u32,
        n_file_offset: u16,
        n_file_extension: u16,
        lpstr_def_ext: *const u16,
        l_cust_data: usize,
        lpfn_hook: *const core::ffi::c_void,
        lp_template_name: *const u16,
        pv_reserved: *mut core::ffi::c_void,
        dw_reserved: u32,
        flags_ex: u32,
    }
    #[link(name = "comdlg32")]
    extern "system" {
        fn GetSaveFileNameW(ofn: *mut OpenFileNameW) -> i32;
    }
    const OFN_OVERWRITEPROMPT: u32 = 0x0000_0002;
    const OFN_NOCHANGEDIR: u32 = 0x0000_0008;
    const OFN_PATHMUSTEXIST: u32 = 0x0000_0800;
    const OFN_EXPLORER: u32 = 0x0008_0000;

    let mut buf: Vec<u16> = suggested.as_os_str().encode_wide().collect();
    buf.push(0);
    if buf.len() > 32_768 {
        // keep a terminating NUL inside OPENFILENAME's 32,768-unit lpstrFile limit
        buf.truncate(32_767);
        buf.push(0);
    }
    buf.resize(32_768, 0);
    let ext = suggested
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    let filter: Vec<u16> = if ext.is_empty() {
        "所有文件 (*.*)\0*.*\0\0".encode_utf16().collect()
    } else {
        format!("{ext} 文件 (*.{ext})\0*.{ext}\0所有文件 (*.*)\0*.*\0\0").encode_utf16().collect()
    };
    // the extension the dialog appends when a bare name is typed (`notes` -> `notes.md`)
    let def_ext: Vec<u16> = if ext.is_empty() {
        Vec::new()
    } else {
        format!("{ext}\0").encode_utf16().collect()
    };
    let title: Vec<u16> = "另存为".encode_utf16().chain(std::iter::once(0)).collect();
    let mut ofn = OpenFileNameW {
        l_struct_size: std::mem::size_of::<OpenFileNameW>() as u32,
        hwnd_owner: owner.unwrap_or(0) as *mut core::ffi::c_void,
        h_instance: std::ptr::null_mut(),
        lpstr_filter: filter.as_ptr(),
        lpstr_custom_filter: std::ptr::null_mut(),
        n_max_cust_filter: 0,
        n_filter_index: 1,
        lpstr_file: buf.as_mut_ptr(),
        n_max_file: buf.len() as u32,
        lpstr_file_title: std::ptr::null_mut(),
        n_max_file_title: 0,
        lpstr_initial_dir: std::ptr::null(),
        lpstr_title: title.as_ptr(),
        flags: OFN_OVERWRITEPROMPT | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST | OFN_EXPLORER,
        n_file_offset: 0,
        n_file_extension: 0,
        lpstr_def_ext: if def_ext.is_empty() {
            std::ptr::null()
        } else {
            def_ext.as_ptr()
        },
        l_cust_data: 0,
        lpfn_hook: std::ptr::null(),
        lp_template_name: std::ptr::null(),
        pv_reserved: std::ptr::null_mut(),
        dw_reserved: 0,
        flags_ex: 0,
    };
    let ok = unsafe { GetSaveFileNameW(&mut ofn) };
    if ok == 0 {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
    if len == 0 {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..len])))
}

#[cfg(not(windows))]
fn pick_save_path(_owner: Option<isize>, suggested: &Path) -> Option<PathBuf> {
    Some(suggested.to_path_buf())
}

/// `on_download` for every webview that can host the chat page. Returning `false` on a
/// `Requested` event cancels the download (wry: `args.SetCancel(true)`); returning `true` lets
/// wry write to the path we put in `destination`.
fn handle_download(
    app: &AppHandle,
    owner: &str,
    webview: &Webview,
    event: tauri::webview::DownloadEvent<'_>,
) -> bool {
    use tauri::webview::DownloadEvent as E;
    match event {
        E::Requested { url, destination } => {
            DOWNLOAD_CANCELLED.store(false, Ordering::SeqCst);
            let suggested = download_suggested_path(destination, &url);
            match pick_save_path(owner_hwnd(app, owner), &suggested) {
                Some(path) => {
                    *destination = path;
                    true
                }
                None => {
                    DOWNLOAD_CANCELLED.store(true, Ordering::SeqCst);
                    false
                }
            }
        }
        E::Finished { path, success, .. } => {
            if !success && DOWNLOAD_CANCELLED.swap(false, Ordering::SeqCst) {
                // the user dismissed the Save-As dialog: nothing failed, nothing to announce
                return true;
            }
            let done = DownloadFinished {
                path: path.map(|p| p.to_string_lossy().into_owned()),
                success,
            };
            let _ = webview.eval(download_toast_script(&done));
            true
        }
        _ => true,
    }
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
            let (width, height) = popup_dimensions(url.as_str(), features.size());
            let label = format!("popup-{}", POPUP_SEQ.fetch_add(1, Ordering::SeqCst));
            let dl_app = route.app.clone();
            // the dialog is modal to the popup itself, not to the window that owns the popup
            let dl_owner = label.clone();
            let mut builder =
                WebviewWindowBuilder::new(&route.app, &label, WebviewUrl::External(url.clone()))
                    // Windows: the popup MUST share the caller's WebView2 environment, and that
                    // is what carries the account's cookie jar / proxy into the popup. With an
                    // environment present wry skips `create_environment`, so `data_directory`
                    // below is a no-op for the popup (kept as the account-window identity key).
                    .window_features(features)
                    .data_directory(route.data_dir.clone())
                    // every popup takes its title from the document as soon as the page has one:
                    // the about:blank auth stub stops showing `about:blank`, an http popup shows
                    // the page title instead of its URL
                    .title(if url.as_str() == "about:blank" { "MuseDesk" } else { url.as_str() })
                    .inner_size(width, height)
                    .on_document_title_changed(|window, title| {
                        if !title.trim().is_empty() {
                            let _ = window.set_title(&title);
                        }
                    })
                    .on_download(move |webview, event| handle_download(&dl_app, &dl_owner, &webview, event))
                    .on_permission_request(|_, kind| permission_response(kind));
            if let Some(ua) = &route.user_agent {
                builder = builder.user_agent(ua);
            }
            #[cfg(windows)]
            if let Some(owner) = route.app.get_window(&route.owner) {
                // owned window: stays above its owner and dies with it (Electron `parent`).
                // `owner_raw(hwnd)` (tao `with_owner_window` -> `Parent::OwnedBy`, i.e. an
                // owned top-level window) — NOT `parent_raw`, which is `Parent::ChildOf`
                // (`WS_CHILD`, pinned inside the owner's client area). The owner is resolved
                // with `get_window`: `get_webview_window("main")` stops resolving as soon as an
                // account page (child webview `acct-<id>`) lives on `main` — see `main_window`.
                match owner.hwnd() {
                    Ok(hwnd) => builder = builder.owner_raw(hwnd),
                    Err(_) => return tauri::webview::NewWindowResponse::Deny,
                }
            }
            #[cfg(not(windows))]
            if let Some(owner) = route.app.get_webview_window(&route.owner) {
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

/// Builds (or returns) the isolated webview for one account.
///
/// The account page is **not** its own OS window any more: it is a child `Webview` of the main
/// window (`Window::add_child`), laid over `#stage`. That is what "one piece" means here — the
/// page is part of the MuseDesk window: it moves / minimizes / restores / maximizes with it, it
/// can never be dragged off the stage or left behind as a floating white window, and there is no
/// screen-coordinate math left to get wrong. (Before: a frameless `WebviewWindow` parented to
/// `main` and positioned by `inner_position` + scale factor; a second instance of that window or
/// a maximize transition could park it a few px off the stage.)
///
/// Isolation is unchanged: `data_directory` = `<appData>/accounts/<accountId>` (Electron
/// `persist:muse-acct-<id>` equivalent), optional `user_agent`, optional `proxy_url`.
///
/// The view is created at **zero size** (`WebviewBuilder` has no `visible` flag and wry defaults
/// to `visible: true`, so a full-size child would paint over the chat panel for one event-loop
/// turn before `hide()` is handled) and `hide()`n right away; the caller that actually shows it
/// (`activate_account`, `theater_cmds::activate_window`) calls `apply_view_rect` first and
/// `show()` last. A view created for the chat tab (`show: Some(false)`) therefore never flashes
/// over the chat panel and — thanks to `.focused(false)` — never pulls keyboard focus out of the
/// chat input either.
///
/// Call this only from an **async** command: `Window::add_child` posts the build to the main
/// thread and blocks on `rx.recv()` (tauri window/mod.rs:1256), while a sync `#[tauri::command]`
/// itself runs on the main thread — calling it from one would deadlock.
pub(crate) fn ensure_account_view(
    app: &AppHandle,
    app_data_dir: &Path,
    account: &Account,
) -> Result<Webview, String> {
    let label = account_label(&account.id);
    if let Some(existing) = app.get_webview(&label) {
        return Ok(existing);
    }

    let spec = view_spec(account, app_data_dir)?;
    let url = tauri::Url::parse(&spec.url).map_err(|e| format!("invalid account url: {e}"))?;
    let popup_route = PopupRoute {
        app: app.clone(),
        owner: "main".to_string(),
        data_dir: spec.data_dir.clone(),
        user_agent: spec.user_agent.clone(),
    };

    let dl_app = app.clone();
    let mut builder = tauri::webview::WebviewBuilder::new(spec.label.as_str(), WebviewUrl::External(url))
        .data_directory(spec.data_dir)
        // a child webview is created focused by default (wry MoveFocus) — a chat-tab bind with
        // `show: Some(false)` must not pull the caret out of the chat input
        .focused(false)
        // rev67w16: every download (the chat's 「下载为 Markdown 文件」 / 「下载为 PDF」 blob
        // links included) asks for a path first — see `handle_download`
        .on_download(move |webview, event| handle_download(&dl_app, "main", &webview, event))
        .on_permission_request(|_, kind| permission_response(kind))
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

    let main = app
        .get_window("main")
        .ok_or_else(|| "main window is missing".to_string())?;
    let built = main
        .add_child(
            builder,
            // zero size on purpose: `WebviewBuilder` has no `visible(false)` and wry creates
            // every child visible, so anything bigger would paint over the chat panel for one
            // event-loop turn before `hide()` below is handled. The caller sets the real rect
            // (`apply_view_rect`) and only then `show()`s the view.
            LogicalPosition::new(0.0, 0.0),
            LogicalSize::new(0.0, 0.0),
        )
        .map_err(|e| e.to_string())?;
    let _ = built.hide();
    // per-account zoom (Electron `webContents.setZoomFactor`): applied once the view exists;
    // a later change goes through `update_account` while the view is live.
    let _ = built.set_zoom(account.zoom_factor);
    Ok(built)
}

fn emit_snapshot(app: &AppHandle, snap: &StateSnapshot) {
    let _ = app.emit("state-changed", snap);
}

/// Glues every existing account webview (visible or not) to the stage rect. Called whenever the
/// stage rect changes, so a view left open behind the active one cannot keep a stale position and
/// poke out of the stage after the main window moves / resizes.
fn apply_stage_to_windows(app: &AppHandle, stage: LogicalRect) -> Result<(), String> {
    for (label, view) in app.webviews() {
        if label.starts_with("acct-") {
            let _ = apply_view_rect(&view, stage);
        }
    }
    Ok(())
}

/// Hides all account webviews except `keep` — the stage shows one account at a time; leaving older
/// views shown stacks them over the active one and lets a stale one peek out around the edges.
/// Used by both `activate_account` (user clicks an account) and `theater_cmds::activate_window`
/// (a bot step drives an account webview).
pub(crate) fn hide_other_account_windows(app: &AppHandle, keep: &str) {
    let keep_label = account_label(keep);
    for (label, view) in app.webviews() {
        if label.starts_with("acct-") && label != keep_label {
            let _ = view.hide();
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
        let had_window = app.get_webview(&account_label(&id)).is_some();
        (old, new, spec_restart, had_window, next)
    };

    // A failed close aborts the patch instead of recording a dormant account whose window would
    // still run the old UA / proxy.
    if spec_restart && had_window {
        if let Some(view) = app.get_webview(&account_label(&id)) {
            view.close()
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
        if let Some(view) = app.get_webview(&account_label(&id)) {
            if old.url != new.url {
                if let Ok(url) = tauri::Url::parse(&new.url) {
                    let _ = view.navigate(url);
                }
            }
            if (old.zoom_factor - new.zoom_factor).abs() > f64::EPSILON {
                let _ = view.set_zoom(new.zoom_factor);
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
    if let Some(view) = app.get_webview(&account_label(&id)) {
        let _ = view.close();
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

    let view = ensure_account_view(&app, &state.app_data_dir, &account)?;
    apply_view_rect(&view, stage)?;
    hide_other_account_windows(&app, &id);
    if show.unwrap_or(true) {
        view.show().map_err(|e| e.to_string())?;
        let _ = view.set_focus();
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
        if let Some(w) = app.get_webview(&account_label(v)) {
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
    if let Some(view) = app.get_webview(&account_label(&id)) {
        let _ = view.close();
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
        if let Some(w) = app.get_webview(&account_label(v)) {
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
    let view = app
        .get_webview(&account_label(&id))
        .ok_or_else(|| format!("account window is not open: {id}"))?;
    view.eval("window.location.reload()").map_err(|e| e.to_string())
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
    if let Some(view) = app.get_webview(&account_label(&id)) {
        view.close().map_err(|e| format!("close account window: {e}"))?;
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
        if let Some(w) = app.get_webview(&account_label(v)) {
            let _ = w.close();
        }
    }
    emit_snapshot(&app, &snap);
    Ok(snap)
}

/// Shows / hides the account webviews without destroying them (used when the stage switches to
/// the workbench view: the account views are child webviews laid over the stage rect).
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
        if let Some(view) = app.get_webview(&account_label(&id)) {
            if visible && Some(id.as_str()) == active.as_deref() {
                let _ = view.show();
                let _ = view.set_focus();
            } else {
                let _ = view.hide();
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

/// The main OS window, resolved through `Manager::get_window`.
///
/// Never `get_webview_window("main")` here: `Window::is_webview_window()` is
/// `all(webviews on this window have label == window label)` (tauri window/mod.rs), and every
/// open account page is a child webview `acct-<id>` on `main` — so from the moment one account
/// page exists `get_webview_window("main")` returns `None`. Measured 2026-12-24 (rev67w13):
/// the `if let Some(main) = ...` guards then skipped silently and the 最小化 / 最大化 / 关闭
/// buttons answered `ok` while doing nothing (and popups lost their owner window).
fn main_window(app: &AppHandle) -> Result<tauri::Window, String> {
    app.get_window("main")
        .ok_or_else(|| "main window is missing".to_string())
}

#[tauri::command]
fn window_minimize(app: AppHandle) -> Result<(), String> {
    main_window(&app)?.minimize().map_err(|e| e.to_string())
}

#[tauri::command]
fn window_toggle_maximize(app: AppHandle) -> Result<(), String> {
    let main = main_window(&app)?;
    if main.is_maximized().map_err(|e| e.to_string())? {
        main.unmaximize().map_err(|e| e.to_string())
    } else {
        main.maximize().map_err(|e| e.to_string())
    }
}

#[tauri::command]
fn window_close(app: AppHandle) -> Result<(), String> {
    // rev67w14: 「退出程序」— a real quit. `AppHandle::exit` does not emit
    // `WindowEvent::CloseRequested`, which is now intercepted to offer the 关闭 / 后台运行
    // choice; `main.close()` would only re-open that dialog instead of quitting.
    app.exit(0);
    Ok(())
}

/// 「后台运行」: hide the main window to the system tray. The process, every account webview
/// and any running task keep going; the tray icon (left click / 显示主窗口) brings the window
/// back. Never `main.close()` here — the window must survive.
#[tauri::command]
fn window_hide_to_tray(app: AppHandle) -> Result<(), String> {
    // review MEDIUM-1: without a tray icon a hidden window can never be restored — refuse.
    if app.tray_by_id("musedesk-tray").is_none() {
        return Err("tray icon is not available".to_string());
    }
    main_window(&app)?.hide().map_err(|e| e.to_string())
}

/// Brings the main window back from the tray (or from minimized).
fn show_main_window(app: &AppHandle) {
    if let Ok(main) = main_window(app) {
        let _ = main.unminimize();
        let _ = main.show();
        let _ = main.set_focus();
    }
}

/// The system-tray icon (rev67w14): what keeps MuseDesk reachable while it runs in the
/// background. Left click restores the main window; the right-click menu offers 显示主窗口 /
/// 退出 MuseDesk. The icon is the exe's own icon resource (`default_window_icon`).
fn build_tray(app: &tauri::App) -> tauri::Result<()> {
    let show = MenuItem::with_id(app, "tray-show", "显示主窗口", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "tray-quit", "退出 MuseDesk", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &quit])?;
    let mut builder = TrayIconBuilder::with_id("musedesk-tray")
        .tooltip("MuseDesk")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "tray-show" => show_main_window(app),
            "tray-quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }
    builder.build(app)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Entry
// ---------------------------------------------------------------------------

/// Named mutex: only one MuseDesk may own the WebView2 profile directory at a time.
///
/// Measured 2026-12-23: launching a second MuseDesk.exe while the first was alive made tauri's
/// `setup` fail inside the run loop — `WebView2 error: WindowsError(HRESULT(0x8007139F))` ("组或
/// 资源的状态不是执行请求操作的正确状态") — and the process died with `thread 'main' panicked at
/// tauri-2.13.1/src/app.rs:1573: Failed to setup app`, exit code 101. With this guard the second
/// process instead brings the running window to the front and exits 0.
#[cfg(windows)]
fn single_instance_ok() -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn CreateMutexW(
            attrs: *mut core::ffi::c_void,
            initial_owner: i32,
            name: *const u16,
        ) -> *mut core::ffi::c_void;
        fn GetLastError() -> u32;
    }
    const ERROR_ALREADY_EXISTS: u32 = 183;
    let name: Vec<u16> = "Local\\MuseDesk.SingleInstance"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // The handle is intentionally never closed: the mutex lives as long as the process.
    let handle = unsafe { CreateMutexW(std::ptr::null_mut(), 0, name.as_ptr()) };
    if handle.is_null() {
        return true; // cannot tell -> let the app try to start
    }
    unsafe { GetLastError() != ERROR_ALREADY_EXISTS }
}

/// Brings the already-running MuseDesk main window back to the foreground (`SW_RESTORE`), so the
/// second launch feels like "focus the app" instead of "nothing happened".
#[cfg(windows)]
fn focus_running_instance() {
    #[link(name = "user32")]
    extern "system" {
        fn FindWindowW(class: *const u16, title: *const u16) -> *mut core::ffi::c_void;
        fn ShowWindow(hwnd: *mut core::ffi::c_void, cmd: i32) -> i32;
        fn SetForegroundWindow(hwnd: *mut core::ffi::c_void) -> i32;
    }
    let title: Vec<u16> = "MuseDesk"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
        if !hwnd.is_null() {
            ShowWindow(hwnd, 9); // SW_RESTORE (also un-minimizes)
            SetForegroundWindow(hwnd);
        }
    }
}

/// A startup failure must not be a silent `exit 101` on a `windows_subsystem = "windows"` binary
/// (no console -> the panic text goes nowhere). Show it in a native box instead.
#[cfg(windows)]
fn fatal(title: &str, message: &str) {
    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(
            hwnd: *mut core::ffi::c_void,
            text: *const u16,
            caption: *const u16,
            utype: u32,
        ) -> i32;
    }
    let text: Vec<u16> = message.encode_utf16().chain(std::iter::once(0)).collect();
    let caption: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            caption.as_ptr(),
            0x10, // MB_ICONERROR
        );
    }
}

#[cfg(not(windows))]
fn fatal(title: &str, message: &str) {
    eprintln!("{title}: {message}");
}

fn main() {
    #[cfg(windows)]
    {
        if !single_instance_ok() {
            focus_running_instance();
            return;
        }
    }

    let result = tauri::Builder::default()
        // App-level default for every webview that does not set its own handler — this covers
        // the `main` webview, which is created from `tauri.conf.json` and therefore cannot be
        // given a per-builder `.on_permission_request` (the white 「tauri.localhost 显示…」
        // WebView2 permission bubble sat on top of the app's own titlebar).
        .on_permission_request(|_, kind| permission_response(kind))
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
            if let Some(main) = app.get_window("main") {
                // `unstable` turns the window's own webview into a `WebviewKind::WindowChild`
                // (tauri-runtime-wry lib.rs:4323), and `undecorated_resizing::attach_resize_handler`
                // is only called on the `WindowContent` branch (lib.rs:5035) — so a frameless
                // window loses edge-drag resizing. Re-issuing `SetDecorations(false)` runs the
                // `else if window.is_resizable() { attach_resize_handler(...) }` branch
                // (lib.rs:3630-3641) and puts the `TAURI_DRAG_RESIZE_BORDERS` child back.
                // `attach_resize_handler` early-returns when the child already exists, so this is
                // idempotent and harmless on builds that never lost it.
                #[cfg(windows)]
                {
                    let _ = main.set_decorations(false);
                }
                let handle = app.handle().clone();
                main.on_window_event(move |event| match event {
                    tauri::WindowEvent::Moved(_)
                    | tauri::WindowEvent::Resized(_)
                    | tauri::WindowEvent::ScaleFactorChanged { .. } => {
                        let _ = handle.emit("stage-relayout", ());
                    }
                    tauri::WindowEvent::CloseRequested { api, .. } => {
                        // rev67w14: Alt+F4 / taskbar close / anything that asks the OS to close
                        // the window must not destroy it silently — the frontend shows the same
                        // 关闭 / 后台运行 choice as the ✕ button.
                        api.prevent_close();
                        // review MEDIUM-2: a minimized / tray-hidden window would open the dialog
                        // where nobody can see it — bring the window back first.
                        show_main_window(&handle);
                        let _ = handle.emit_to("main", "close-requested", ());
                    }
                    _ => {}
                });
            }

            // rev67w14: the tray icon is how 「后台运行」 comes back. A tray that cannot be
            // created must not abort the shell — 退出程序 still works without it.
            if let Err(e) = build_tray(app) {
                eprintln!("tray icon unavailable: {e}");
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
            window_hide_to_tray,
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
        .run(tauri::generate_context!());
    if let Err(e) = result {
        fatal("MuseDesk 无法启动", &e.to_string());
        std::process::exit(1);
    }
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
        // rev67w15: OAuth / connector popups open as about:blank and are navigated a moment
        // later (`window.open('about:blank','_blank')` + `w.location = authUrl`); refusing the
        // blank document makes window.open return null -> 「无法打开连接页面。请允许弹窗并重试。」
        assert_eq!(classify_new_window(&u("about:blank")), NewWindowAction::Window);
        assert_eq!(classify_new_window(&u("about:srcdoc")), NewWindowAction::Deny);
        assert_eq!(classify_new_window(&u("about:blank#x")), NewWindowAction::Deny);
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
        // rev67w15: an about:blank popup is an auth hand-off stub -> auth size
        assert_eq!(popup_size("about:blank"), (540.0, 720.0));
    }

    #[test]
    fn popup_dimensions_prefer_the_page_request_and_fall_back_to_electron_sizes() {
        // no width/height in window.open() -> Electron sizes (about:blank = auth stub)
        assert_eq!(popup_dimensions("about:blank", None), (540.0, 720.0));
        assert_eq!(popup_dimensions("https://accountscenter.meta.com/", None), (1120.0, 780.0));
        // the page asked for a size -> use it
        assert_eq!(
            popup_dimensions("https://muse.ai/login", Some(tauri::LogicalSize::new(520.0, 640.0))),
            (520.0, 640.0)
        );
        assert_eq!(
            popup_dimensions("about:blank", Some(tauri::LogicalSize::new(420.0, 560.0))),
            (420.0, 560.0)
        );
        // a degenerate 0x0 request falls back instead of creating an invisible popup
        assert_eq!(
            popup_dimensions("about:blank", Some(tauri::LogicalSize::new(0.0, 0.0))),
            (540.0, 720.0)
        );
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
        // rev67w15: about:blank popups are allowed, the page's own width/height wins, and every
        // popup is renamed from the document title once the page has one
        assert!(src.contains("\"about\" if url.as_str() == \"about:blank\" => NewWindowAction::Window"));
        assert!(src.contains("let (width, height) = popup_dimensions(url.as_str(), features.size());"));
        assert!(src.contains("Some(size) if size.width > 0.0 && size.height > 0.0 => (size.width, size.height),"));
        assert!(src.contains(".on_document_title_changed(|window, title| {"));
        assert!(src.contains("if auth_like_popup(url) || url == \"about:blank\" {"));
        // the blank popup must not sit in the taskbar titled `about:blank`
        assert!(src.contains(".title(if url.as_str() == \"about:blank\" { \"MuseDesk\" } else { url.as_str() })"));
        // mailto:/tel: must go straight to ShellExecuteW, never through cmd.exe (a site URL
        // with `&` in it would otherwise run the tail as a command)
        assert!(src.contains("ShellExecuteW"));
        assert!(!src.contains("Command::new(\"cmd\")"));
    }

    #[test]
    fn account_view_is_a_child_webview_of_the_main_window() {
        // "one piece" (rev67w12): the account page is a child Webview of `main`, not a frameless
        // OS window parented to it. The old shape positioned a separate window in *screen*
        // coordinates (`inner_position` + scale) — that is what could drift off the stage.
        let src = include_str!("main.rs");
        let src = match src.find("#[cfg(test)]") {
            Some(i) => &src[..i],
            None => src,
        };
        assert!(src.contains(".add_child("));
        assert!(src.contains("tauri::webview::WebviewBuilder::new(spec.label.as_str()"));
        assert!(src.contains("pub(crate) fn apply_view_rect(view: &Webview"));
        // no screen-space placement helpers may survive
        assert!(!src.contains("fn screen_rect("));
        assert!(!src.contains("fn apply_rect("));
        // an account must never be built as its own OS window again
        assert!(!src.contains("WebviewWindowBuilder::new(app, &spec.label"));
        // BLOCKER-1: `unstable` moves the window's own webview off the `WindowContent` branch
        // (tauri-runtime-wry lib.rs:4323), which is the only place the frameless-window
        // `TAURI_DRAG_RESIZE_BORDERS` child gets attached (lib.rs:5035). Re-issuing
        // `set_decorations(false)` after the window exists runs the `SetDecorations` branch
        // (lib.rs:3630-3641) and puts edge-drag resizing back.
        assert!(src.contains("main.set_decorations(false)"));
        // HIGH-1: a child webview is created focused; a chat-tab bind (`show: Some(false)`) must
        // not pull the caret out of the chat input.
        // (trailing newline so the prose mention of `.focused(false)` in the doc comment above
        // cannot satisfy this — only the builder call can)
        assert!(src.contains(".focused(false)\r\n"));
        // HIGH-2: the child is created at zero size — `WebviewBuilder` has no `visible(false)`
        // and wry creates children visible, so a full-size child would paint one frame over the
        // chat panel before the queued `hide()` is handled.
        assert!(src.contains("LogicalPosition::new(0.0, 0.0)"));
        assert!(src.contains("LogicalSize::new(0.0, 0.0)"));
        // WebView2's native 「<origin> 想要…」 bubble only appears when nothing answers the
        // request: every webview we create has to answer it in-process — the app-level default
        // (main webview, built from tauri.conf.json), the account child webview, and each popup.
        assert_eq!(
            src.matches(".on_permission_request(|_, kind| permission_response(kind))")
                .count(),
            3
        );
    }

    #[test]
    fn permission_policy_answers_in_process() {
        use tauri::webview::{PermissionKind as K, PermissionResponse as R};
        // what a chat client legitimately needs: granted silently (Electron grants by default)
        assert_eq!(permission_response(K::Notifications), R::Allow);
        assert_eq!(permission_response(K::Microphone), R::Allow);
        assert_eq!(permission_response(K::Camera), R::Allow);
        assert_eq!(permission_response(K::ClipboardRead), R::Allow);
        assert_eq!(permission_response(K::Autoplay), R::Allow);
        assert_eq!(permission_response(K::AutomaticDownloads), R::Allow);
        // everything else is refused instead of drawing a browser prompt
        assert_eq!(permission_response(K::Geolocation), R::Deny);
        assert_eq!(permission_response(K::DisplayCapture), R::Deny);
        assert_eq!(permission_response(K::LocalFonts), R::Deny);
        assert_eq!(permission_response(K::FileSystemAccess), R::Deny);
        assert_eq!(permission_response(K::Other), R::Deny);
        // nothing falls through to the browser default (= keep asking, i.e. draw the bubble)
        assert_ne!(permission_response(K::Geolocation), R::Default);
    }

    #[test]
    fn titlebar_commands_resolve_the_main_window_not_a_webview_window() {
        // rev67w13 (measured 2026-12-24): after rev67w12 every account page is a child webview
        // `acct-<id>` on the `main` window, and `Window::is_webview_window()` is
        // `all(webviews on this window have label == window label)` — so
        // `app.get_webview_window("main")` returned None and 最小化 / 最大化 / 关闭 became
        // silent no-ops (the invoke answered `ok`, the OS window never moved). All three
        // commands must go through `Manager::get_window`, and popup ownership too.
        let src = include_str!("main.rs");
        let src = match src.find("#[cfg(test)]") {
            Some(i) => &src[..i],
            None => src,
        };
        assert!(src.contains("fn main_window(app: &AppHandle) -> Result<tauri::Window, String>"));
        assert!(src.contains("if let Some(main) = app.get_window(\"main\") {"));
        assert!(!src.contains("app.get_webview_window(\"main\")"));
        assert!(src.contains("main_window(&app)?.minimize()"));
        assert!(src.contains("let main = main_window(&app)?;"));
        // rev67w14: window_close is now a real quit (app.exit), not main.close()
        assert!(!src.contains("main_window(&app)?.close()"));
        assert!(src.contains("if let Some(owner) = route.app.get_window(&route.owner) {"));
        assert!(src.contains("builder.owner_raw(hwnd)"));
        // setup must grab the window the same way (it runs before any child webview exists,
        // but a second child webview anywhere would silently disable `set_decorations`)
        assert!(src.contains("if let Some(main) = app.get_window(\"main\") {"));
    }
    #[test]
    fn close_button_offers_background_run_and_the_tray_brings_the_window_back() {
        // rev67w14: ✕ no longer quits straight away — the frontend shows 关闭 / 后台运行, and
        // 后台运行 hides the window behind a tray icon. Alt+F4 goes through the same dialog
        // (`CloseRequested` is prevented and re-emitted to the `main` webview).
        let src = include_str!("main.rs");
        let src = match src.find("#[cfg(test)]") {
            Some(i) => &src[..i],
            None => src,
        };
        assert!(src.contains("fn window_hide_to_tray(app: AppHandle) -> Result<(), String>"));
        assert!(src.contains("main_window(&app)?.hide().map_err(|e| e.to_string())"));
        assert!(src.contains("TrayIconBuilder::with_id(\"musedesk-tray\")"));
        assert!(src.contains(".show_menu_on_left_click(false)"));
        assert!(src.contains("MenuItem::with_id(app, \"tray-show\", \"显示主窗口\", true, None::<&str>)?"));
        assert!(src.contains("MenuItem::with_id(app, \"tray-quit\", \"退出 MuseDesk\", true, None::<&str>)?"));
        assert!(src.contains("tauri::WindowEvent::CloseRequested { api, .. } => {"));
        assert!(src.contains("api.prevent_close();"));
        assert!(src.contains("show_main_window(&handle);"));
        assert!(src.contains("if app.tray_by_id(\"musedesk-tray\").is_none() {"));
        assert!(src.contains("return Err(\"tray icon is not available\".to_string());"));
        assert!(src.contains("handle.emit_to(\"main\", \"close-requested\", ())"));
        assert!(src.contains("app.exit(0);"));
        assert!(src.contains("if let Err(e) = build_tray(app) {"));
        // frontend: the dialog exists, ✕ opens it, 后台运行 calls the tray command, 退出 calls
        // window_close, and the Rust `close-requested` event opens the same dialog
        let html = include_str!("../ui/index.html");
        assert!(html.contains("id=\"close-dialog\""));
        assert!(html.contains("id=\"close-dialog-tray\""));
        assert!(html.contains("id=\"close-dialog-quit\""));
        assert!(html.contains("id=\"close-dialog-cancel\""));
        let js = include_str!("../ui/app.js");
        assert!(js.contains("window_hide_to_tray"));
        assert!(js.contains("close-requested"));
        assert!(js.contains("$(\"btn-close\").addEventListener(\"click\", () => openCloseDialog())"));
    }

    #[test]
    fn downloads_ask_where_to_save_and_report_where_the_file_went() {
        // rev67w16: Electron shows a Save-As dialog for every download (`will-download` with no
        // save path set) and pushes progress to the window. MuseDesk registered no `on_download`,
        // so wry's default started handler (`|_, _| true`) kept the suggestion and called
        // SetResultFilePath(Downloads\<name>) + SetHandled(true) -> the blob link in the chat's
        // 「更多选项 → 下载为 Markdown 文件」 wrote straight into Downloads with no dialog and no
        // notice (measured 2026-12-25: `laobing-freestyle.md`, 2969 B, silent).
        // normalise CRLF so the assertions below can quote whole blocks
        let src = include_str!("main.rs").replace("\r\n", "\n");
        let src = match src.find("#[cfg(test)]") {
            Some(i) => &src[..i],
            None => &src[..],
        };
        // both webviews that can host the chat page register the handler (account child + popup)
        assert_eq!(src.matches(".on_download(move |webview, event| handle_download(").count(), 2);
        assert!(src.contains(
            ".on_download(move |webview, event| handle_download(&dl_app, \"main\", &webview, event))"
        ));
        // Requested: ask for a path, hand it to wry (`SetResultFilePath` + `SetHandled(true)`),
        // and cancel when the dialog is dismissed (`false` -> `SetCancel(true)`)
        assert!(src.contains("*destination = path;"));
        assert!(src.contains("GetSaveFileNameW"));
        assert!(src.contains("OFN_OVERWRITEPROMPT | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST | OFN_EXPLORER"));
        assert!(src.contains(
            "let ok = unsafe { GetSaveFileNameW(&mut ofn) };\n    if ok == 0 {\n        return None;\n    }"
        ));
        // the dialog appends the suggested extension, shows a readable filter label, and keeps a
        // NUL inside OPENFILENAME's lpstrFile limit
        assert!(src.contains("lpstr_def_ext: if def_ext.is_empty() {"));
        assert!(src.contains("format!(\"{ext} 文件 (*.{ext})\\0*.{ext}\\0所有文件 (*.*)\\0*.*\\0\\0\")"));
        assert!(src.contains("buf.truncate(32_767);"));
        // the popup's dialog is modal to the popup itself, not to the window that owns it
        assert!(src.contains("let dl_owner = label.clone();"));
        assert!(!src.contains("let dl_owner = route.owner.clone();"));
        // without %USERPROFILE% (Linux / macOS) the path is still absolute
        assert!(src.contains("std::env::temp_dir().join(name)"));
        // Finished: the page that started the download is told (`Webview::eval`), so the user
        // sees where the file went even though the account page covers the shell document
        assert!(src.contains("let _ = webview.eval(download_toast_script(&done));"));
        assert!(src.contains("struct DownloadFinished"));
        // dismissing the dialog is not a failure: Finished must stay quiet for it
        assert!(src.contains("static DOWNLOAD_CANCELLED: AtomicBool = AtomicBool::new(false);"));
        assert!(src.contains("if !success && DOWNLOAD_CANCELLED.swap(false, Ordering::SeqCst) {"));
        assert!(src.contains("DOWNLOAD_CANCELLED.store(true, Ordering::SeqCst);"));
        assert!(src.contains("DOWNLOAD_CANCELLED.store(false, Ordering::SeqCst);"));
        // the dialog starts at WebView2's own suggestion (Downloads\<a.download name>)
        assert_eq!(
            download_file_name(
                Path::new(r"C:\Users\me\Downloads\laobing-freestyle.md"),
                &u("blob:https://muse.ai/3b135089-38f3-4c40-b957-d49fb77fe582")
            ),
            "laobing-freestyle.md"
        );
        assert_eq!(
            download_file_name(Path::new(""), &u("https://muse.ai/files/laobing-instabox.pdf?x=1")),
            "laobing-instabox.pdf"
        );
        assert_eq!(
            download_file_name(Path::new(""), &u("blob:https://muse.ai/3b135089-38f3-4c40-b957-d49fb77fe582")),
            "download"
        );
        assert_eq!(
            download_suggested_path(
                Path::new(r"C:\Users\me\Downloads\laobing-freestyle.md"),
                &u("blob:https://muse.ai/x")
            ),
            PathBuf::from(r"C:\Users\me\Downloads\laobing-freestyle.md")
        );
        // the toast text: 已保存 <path> on success, 下载完成 without a path, 下载失败 otherwise
        let ok = download_toast_script(&DownloadFinished {
            path: Some(r"C:\Users\me\Downloads\laobing-freestyle.md".to_string()),
            success: true,
        });
        assert!(ok.contains("\"musedesk-download-toast\""), "{}", ok);
        assert!(ok.contains("已保存 C:\\\\Users\\\\me\\\\Downloads\\\\laobing-freestyle.md"), "{}", ok);
        assert!(ok.contains("position:fixed"), "{}", ok);
        assert!(ok.contains("setTimeout(() => el.remove(), 6000)"), "{}", ok);
        let no_path = download_toast_script(&DownloadFinished { path: None, success: true });
        assert!(no_path.contains("\"下载完成\""), "{}", no_path);
        let failed = download_toast_script(&DownloadFinished {
            path: Some(r"C:\x.md".to_string()),
            success: false,
        });
        assert!(failed.contains("\"下载失败\""), "{}", failed);
        // a quote in a file name cannot break out of the JS string literal
        let quoted = download_toast_script(&DownloadFinished {
            path: Some("C:\\a\"b.md".to_string()),
            success: true,
        });
        assert!(quoted.contains("C:\\\\a\\\"b.md"), "{}", quoted);
    }
}
