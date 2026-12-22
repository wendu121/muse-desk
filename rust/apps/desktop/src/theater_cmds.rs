//! P2 command layer: DOM automation in account webviews (`theater`), broadcast, handoff.
//!
//! Everything runs through `eval_with_callback` on the account's `WebviewWindow`: the script
//! returns a JSON string (`{ ok, value | error }`) which Tauri serialises once more, so the
//! callback value is a JSON *string* containing JSON. `eval_value` unwraps both layers and maps
//! a timeout to `Err("theater eval timed out")`.

use crate::{apply_rect, ensure_account_window, hide_other_account_windows, screen_rect, AppState};
use musedesk_runtime::account::Account;
use musedesk_runtime::broadcast::{
    plan_broadcast, BroadcastOptions, BroadcastResult, BroadcastTargetResult,
    BROADCAST_COMPOSER_TIMEOUT_MS, BROADCAST_TARGET_GAP_MS, ERR_COMPOSER_NOT_READY, ERR_SEND_FAILED,
};
use musedesk_runtime::handoff::{
    plan_handoff, HandoffRequest, HANDOFF_COMPOSER_TIMEOUT_MS, SIDE_CHAT_COMPOSER_TIMEOUT_MS,
    SIDE_CHAT_SETTLE_MS,
};
use musedesk_runtime::site::is_muse_host;
use musedesk_runtime::theater::{
    conversation_from_raw, dom_set_composer_script, extract_conversation_script,
    extract_last_reply_script, fallback_context, ConversationContext, COMPOSER_NON_EMPTY_SCRIPT,
    DISPATCH_ENTER_SCRIPT, ERROR_PAGE_ORIGIN_SCRIPT, FALLBACK_CLICK_SEND_SCRIPT, HAS_COMPOSER_SCRIPT,
    IS_EMPTY_NEW_SIDE_CHAT_SCRIPT, NEW_SIDE_CHAT_SCRIPT,
};
use musedesk_runtime::view_spec::account_label;
use serde::Serialize;
use serde_json::Value;
use std::time::Duration;
use tauri::{AppHandle, Manager, State, WebviewWindow};

fn lock_err() -> String {
    "state mutex poisoned".to_string()
}

/// Evaluates `script` (a JS expression) in `win` and returns its JSON value.
pub(crate) async fn eval_value(
    win: &WebviewWindow,
    script: &str,
    timeout_ms: u64,
) -> Result<Value, String> {
    let (tx, rx) = tokio::sync::oneshot::channel::<String>();
    let tx = std::sync::Mutex::new(Some(tx));
    let js = format!(
        "(function(){{ try {{ return JSON.stringify({{ ok: true, value: ({script}) }}); }} catch (e) {{ return JSON.stringify({{ ok: false, error: String(e) }}); }} }})()"
    );
    win.eval_with_callback(js, move |raw| {
        if let Ok(mut guard) = tx.lock() {
            if let Some(sender) = guard.take() {
                let _ = sender.send(raw);
            }
        }
    })
    .map_err(|e| e.to_string())?;

    let raw = tokio::time::timeout(Duration::from_millis(timeout_ms), rx)
        .await
        .map_err(|_| "theater eval timed out".to_string())?
        .map_err(|_| "theater eval channel closed".to_string())?;

    // WebView2 returns the JS string result as a JSON string, i.e. double encoded.
    let outer: Value =
        serde_json::from_str(&raw).map_err(|e| format!("bad eval result: {e}"))?;
    let inner_text = match outer {
        Value::String(s) => s,
        other => other.to_string(),
    };
    let inner: Value = serde_json::from_str(&inner_text)
        .map_err(|e| format!("bad eval payload: {e}"))?;

    if inner.get("ok").and_then(Value::as_bool) == Some(true) {
        Ok(inner.get("value").cloned().unwrap_or(Value::Null))
    } else {
        Err(inner
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("eval failed")
            .to_string())
    }
}

fn account_window(app: &AppHandle, account_id: &str) -> Result<WebviewWindow, String> {
    app.get_webview_window(&account_label(account_id))
        .ok_or_else(|| format!("account window not open: {account_id}"))
}

/// Brings the account webview on stage (creating it if hibernated) and focuses it.
pub(crate) async fn activate_window(
    app: &AppHandle,
    state: &AppState,
    account: &Account,
) -> Result<WebviewWindow, String> {
    let stage = {
        let inner = state.inner.lock().map_err(|_| lock_err())?;
        inner.stage
    };
    let win = ensure_account_window(app, &state.app_data_dir, account, stage)?;
    apply_rect(&win, screen_rect(app, stage)?)?;
    hide_other_account_windows(app, &account.id);
    win.show().map_err(|e| e.to_string())?;
    let _ = win.set_focus();
    Ok(win)
}

/// Minimum gap between two `chrome-error` reload attempts inside one composer wait, so a host
/// that refuses the connection is retried about every 5 s instead of on every 250 ms poll.
const ERROR_PAGE_RELOAD_GAP_MS: u64 = 5_000;

/// A navigation that has not replaced the error document (nor produced a composer) for this long
/// is assumed stuck and gets one more `navigate` even though the same error document is showing.
/// Longer than the ~36 s navigation timeout measured for muse.ai, so a slow-but-reachable host is
/// never cut off mid-navigation.
pub(crate) const ERROR_PAGE_STUCK_MS: u64 = 40_000;

/// Side-chat waits pass this instead of the account URL: reloading a `chrome-error` page there
/// lands on the main chat, and the `inject_message` that follows would silently post into the
/// wrong conversation.
pub(crate) const NO_RELOAD_URL: &str = "";

/// Whether the error page should be reloaded. `last_origin` is the `timeOrigin` of the error
/// document already reloaded, `origin` the one showing now, `since_last_ms` the time since the
/// last reload (`None` = none yet).
///
/// A never-seen error document reloads immediately, then at most once per
/// `ERROR_PAGE_RELOAD_GAP_MS`. The document that was already reloaded stays current while its
/// navigation is in flight, so it is left alone until `ERROR_PAGE_STUCK_MS` — a navigation that
/// never lands gets one more try instead of being re-issued every 5 s.
fn error_page_reload_due(last_origin: Option<&str>, origin: &str, since_last_ms: Option<u64>) -> bool {
    let Some(ms) = since_last_ms else {
        return true;
    };
    if ms >= ERROR_PAGE_STUCK_MS {
        return true;
    }
    last_origin != Some(origin) && ms >= ERROR_PAGE_RELOAD_GAP_MS
}

/// Polls `HAS_COMPOSER_SCRIPT` every 250 ms until the composer shows up or the budget expires.
/// A poll that lands on Chromium's network-error page (`ERROR_PAGE_ORIGIN_SCRIPT`) navigates the
/// webview back to `url` — once per error document, at most once per `ERROR_PAGE_RELOAD_GAP_MS`
/// — and keeps waiting, so a cold start that hit an unreachable host recovers without a manual
/// click. A pending reload is never re-issued: the old error document stays current until that
/// navigation commits (composer) or fails (a new document with a new `timeOrigin`). Pass
/// `NO_RELOAD_URL` to disable reloads.
pub(crate) async fn wait_for_composer(win: &WebviewWindow, timeout_ms: u64, url: &str) -> bool {
    let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms);
    let mut last_reload: Option<tokio::time::Instant> = None;
    let mut last_origin: Option<String> = None;
    loop {
        if let Ok(Value::Bool(true)) = eval_value(win, HAS_COMPOSER_SCRIPT, 2_000).await {
            return true;
        }
        if !url.is_empty() {
            if let Ok(Value::String(origin)) = eval_value(win, ERROR_PAGE_ORIGIN_SCRIPT, 2_000).await {
                let since_last_ms = last_reload
                    .map(|t| tokio::time::Instant::now().duration_since(t).as_millis() as u64);
                if !origin.is_empty()
                    && error_page_reload_due(last_origin.as_deref(), &origin, since_last_ms)
                {
                    if let Ok(parsed) = url.parse::<tauri::Url>() {
                        last_reload = Some(tokio::time::Instant::now());
                        last_origin = Some(origin);
                        let _ = win.navigate(parsed);
                    }
                }
            }
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

async fn composer_non_empty(win: &WebviewWindow) -> bool {
    matches!(
        eval_value(win, COMPOSER_NON_EMPTY_SCRIPT, 2_000).await,
        Ok(Value::Bool(true))
    )
}

/// Writes `text` into the composer and, when `auto_send`, clicks send then falls back to Enter.
/// Mirrors the `isVisible = false` branch of `injectMessageUniversal` (account views are hidden
/// while a broadcast/handoff walks over them).
pub(crate) async fn inject_message(win: &WebviewWindow, text: &str, auto_send: bool) -> bool {
    let inserted = matches!(
        eval_value(win, &dom_set_composer_script(text), 3_000).await,
        Ok(Value::Bool(true))
    );
    if !inserted {
        return false;
    }
    if !auto_send {
        return true;
    }
    let _ = eval_value(win, FALLBACK_CLICK_SEND_SCRIPT, 3_000).await;
    tokio::time::sleep(Duration::from_millis(140)).await;
    if composer_non_empty(win).await {
        let _ = eval_value(win, DISPATCH_ENTER_SCRIPT, 3_000).await;
    }
    true
}

/// Total budget for the side-chats panel content to show a clickable entry once the panel is
/// open — Electron's `SIDE_CHAT_PANEL_WAIT_MS` in `clickPanelNewSideChat` (follow-up #4).
/// The live site renders the panel asynchronously, so the old fixed 5 x 200 ms attempt loop gave
/// up while the 「新旁聊」 entry (or the legacy compose button) was still painting.
const SIDE_CHAT_PANEL_WAIT_MS: u64 = 2_000;
/// Step between panel content polls — Electron's `SIDE_CHAT_POLL_MS`.
const SIDE_CHAT_POLL_MS: u64 = 150;

/// True when the account webview already shows an assistant reply — Electron's
/// `extractLastAssistantReply(wc, 400)` in `clickNewSideChat` (any eval error counts as "no reply").
async fn has_reply(win: &WebviewWindow) -> bool {
    match eval_value(win, &extract_last_reply_script(400), 3_000).await {
        Ok(Value::String(s)) => !s.trim().is_empty(),
        _ => false,
    }
}

/// Opens a new side chat.
///
/// Already on an empty new side chat -> `true` without clicking anything: Electron's
/// `clickNewSideChat` returns early when `IS_EMPTY_NEW_SIDE_CHAT_SCRIPT` is true and there is no
/// assistant reply yet. On the 2026-12-22 live DOM that state is `/thread/new`: the 「新旁聊」
/// header is in the top strip, and the trigger / panel / legacy compose button are all gone, so
/// the script alone would answer `'none'` and the old code reported failure.
///
/// Otherwise `NEW_SIDE_CHAT_SCRIPT` returns `compose` (done), `trigger` (panel just opened — wait
/// `SIDE_CHAT_SETTLE_MS` and retry), `pending` (panel visible, entry not rendered yet — poll every
/// `SIDE_CHAT_POLL_MS` until `SIDE_CHAT_PANEL_WAIT_MS` runs out, the panel stays open) or `none`
/// (no entry point on this page).
///
/// The panel poll mirrors Electron's `clickPanelNewSideChat` (follow-up #4): one trigger click at
/// most, then a 2 s deadline at 150 ms steps instead of a fixed number of attempts.
pub(crate) async fn open_new_side_chat(win: &WebviewWindow) -> bool {
    if matches!(
        eval_value(win, IS_EMPTY_NEW_SIDE_CHAT_SCRIPT, 3_000).await,
        Ok(Value::Bool(true))
    ) && !has_reply(win).await
    {
        return true;
    }
    let mut clicked_trigger = false;
    let mut deadline: Option<tokio::time::Instant> = None;
    loop {
        match eval_value(win, NEW_SIDE_CHAT_SCRIPT, 3_000).await {
            Ok(Value::String(s)) if s == "compose" => return true,
            Ok(Value::String(s)) if s == "trigger" => {
                // Electron clicks the switcher once and then only polls the panel; a second
                // `'trigger'` means the panel closed again, so give up instead of toggling it.
                if clicked_trigger {
                    return false;
                }
                clicked_trigger = true;
                tokio::time::sleep(Duration::from_millis(SIDE_CHAT_SETTLE_MS)).await;
                deadline = Some(
                    tokio::time::Instant::now()
                        + Duration::from_millis(SIDE_CHAT_PANEL_WAIT_MS),
                );
            }
            Ok(Value::String(s)) if s == "pending" => {
                let due = *deadline.get_or_insert_with(|| {
                    tokio::time::Instant::now()
                        + Duration::from_millis(SIDE_CHAT_PANEL_WAIT_MS)
                });
                if tokio::time::Instant::now() >= due {
                    return false;
                }
                tokio::time::sleep(Duration::from_millis(SIDE_CHAT_POLL_MS)).await;
            }
            _ => return false,
        }
    }
}

// ---------------------------------------------------------------------------
// theater commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn theater_extract_reply(
    app: AppHandle,
    account_id: String,
    max_length: Option<usize>,
) -> Result<Option<String>, String> {
    let win = account_window(&app, &account_id)?;
    let script = extract_last_reply_script(max_length.unwrap_or(1_500));
    match eval_value(&win, &script, 4_000).await? {
        Value::String(s) if !s.trim().is_empty() => Ok(Some(s.trim().to_string())),
        _ => Ok(None),
    }
}

#[tauri::command]
pub async fn theater_wait_composer(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
    timeout_ms: Option<u64>,
) -> Result<bool, String> {
    let win = account_window(&app, &account_id)?;
    let url = {
        let inner = state.inner.lock().map_err(|_| lock_err())?;
        inner
            .book
            .accounts
            .iter()
            .find(|a| a.id == account_id)
            .map(|a| a.url.clone())
            .ok_or_else(|| format!("unknown account: {account_id}"))?
    };
    Ok(wait_for_composer(&win, timeout_ms.unwrap_or(12_000), &url).await)
}

#[tauri::command]
pub async fn theater_inject_message(
    app: AppHandle,
    account_id: String,
    text: String,
    auto_send: bool,
) -> Result<bool, String> {
    let win = account_window(&app, &account_id)?;
    Ok(inject_message(&win, &text, auto_send).await)
}

#[tauri::command]
pub async fn theater_new_side_chat(app: AppHandle, account_id: String) -> Result<bool, String> {
    let win = account_window(&app, &account_id)?;
    Ok(open_new_side_chat(&win).await)
}

#[tauri::command]
pub async fn theater_extract_conversation(
    app: AppHandle,
    account_id: String,
    max_messages: Option<usize>,
    max_chars: Option<usize>,
) -> Result<ConversationContext, String> {
    let win = account_window(&app, &account_id)?;
    let max_messages = max_messages.unwrap_or(6);
    let max_chars = max_chars.unwrap_or(2_400);

    let raw = eval_value(&win, &extract_conversation_script(max_messages), 4_000).await?;
    let raw_text = match &raw {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    };
    let mut ctx = conversation_from_raw(&raw_text, max_chars);
    if ctx.messages.is_empty() {
        if let Ok(Value::String(reply)) =
            eval_value(&win, &extract_last_reply_script(max_chars), 4_000).await
        {
            ctx = fallback_context(Some(&reply), max_chars);
        }
    }
    Ok(ctx)
}

// ---------------------------------------------------------------------------
// broadcast / handoff
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn broadcast_prompt(
    app: AppHandle,
    state: State<'_, AppState>,
    target_account_ids: Vec<String>,
    text: String,
    new_side_chat: Option<bool>,
    split_first_two: Option<bool>,
) -> Result<BroadcastResult, String> {
    let accounts: Vec<Account> = {
        let inner = state.inner.lock().map_err(|_| lock_err())?;
        inner.book.accounts.clone()
    };
    let options = BroadcastOptions {
        open_new_side_chat: new_side_chat.unwrap_or(false),
        split_first_two: split_first_two.unwrap_or(false),
    };
    let Some(plan) = plan_broadcast(&target_account_ids, &accounts, &text, options) else {
        return Ok(BroadcastResult::default());
    };

    let mut results: Vec<BroadcastTargetResult> = Vec::new();
    for (i, target) in plan.targets.iter().enumerate() {
        if i > 0 {
            tokio::time::sleep(Duration::from_millis(BROADCAST_TARGET_GAP_MS)).await;
        }
        let win = match activate_window(&app, &state, target).await {
            Ok(w) => w,
            Err(e) => {
                results.push(BroadcastTargetResult::fail(&target.id, e));
                continue;
            }
        };
        if !wait_for_composer(&win, BROADCAST_COMPOSER_TIMEOUT_MS, &target.url).await {
            results.push(BroadcastTargetResult::fail(&target.id, ERR_COMPOSER_NOT_READY));
            continue;
        }
        if plan.open_new_side_chat && is_muse_host(&target.url) {
            open_new_side_chat(&win).await;
            tokio::time::sleep(Duration::from_millis(SIDE_CHAT_SETTLE_MS)).await;
            wait_for_composer(&win, SIDE_CHAT_COMPOSER_TIMEOUT_MS, NO_RELOAD_URL).await;
        }
        let ok = inject_message(&win, &plan.text, true).await;
        results.push(if ok {
            BroadcastTargetResult::ok(&target.id)
        } else {
            BroadcastTargetResult::fail(&target.id, ERR_SEND_FAILED)
        });
    }

    Ok(BroadcastResult { results })
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffOutcome {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[tauri::command]
pub async fn handoff_conversation(
    app: AppHandle,
    state: State<'_, AppState>,
    req: HandoffRequest,
) -> Result<HandoffOutcome, String> {
    let accounts: Vec<Account> = {
        let inner = state.inner.lock().map_err(|_| lock_err())?;
        inner.book.accounts.clone()
    };
    let plan = match plan_handoff(&accounts, &req) {
        Ok(p) => p,
        Err(e) => {
            return Ok(HandoffOutcome {
                ok: false,
                error: Some(e.message().to_string()),
            })
        }
    };
    let target = accounts
        .iter()
        .find(|a| a.id == plan.target_account_id)
        .cloned()
        .ok_or_else(|| "target account missing".to_string())?;

    let win = activate_window(&app, &state, &target).await?;
    if !wait_for_composer(&win, HANDOFF_COMPOSER_TIMEOUT_MS, &target.url).await {
        return Ok(HandoffOutcome {
            ok: false,
            error: Some(format!(
                "「{}」输入框加载超时，请确认已登录并处于对话页",
                plan.target_name
            )),
        });
    }
    if plan.open_new_side_chat && is_muse_host(&target.url) {
        open_new_side_chat(&win).await;
        tokio::time::sleep(Duration::from_millis(SIDE_CHAT_SETTLE_MS)).await;
        wait_for_composer(&win, SIDE_CHAT_COMPOSER_TIMEOUT_MS, NO_RELOAD_URL).await;
    }

    let ok = inject_message(&win, &plan.text, plan.auto_send).await;
    if !ok {
        return Ok(HandoffOutcome {
            ok: false,
            error: Some(format!("未能在「{}」中写入接力消息", plan.target_name)),
        });
    }
    Ok(HandoffOutcome {
        ok: true,
        error: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wait_for_composer_reloads_a_chrome_error_page() {
        // a never-seen error document reloads at once, then at most once every 5 s
        assert_eq!(ERROR_PAGE_RELOAD_GAP_MS, 5_000);
        assert_eq!(ERROR_PAGE_STUCK_MS, 40_000);
        assert_eq!(NO_RELOAD_URL, "");
        assert!(error_page_reload_due(None, "100", None), "the first error page reloads at once");
        assert!(!error_page_reload_due(None, "100", Some(0)));
        assert!(!error_page_reload_due(None, "100", Some(4_999)), "the gap throttles repeat reloads");
        assert!(error_page_reload_due(None, "100", Some(5_000)));
        assert!(
            !error_page_reload_due(Some("100"), "100", Some(10_000)),
            "the same error document still showing = its reload is in flight, leave it alone"
        );
        assert!(
            error_page_reload_due(Some("100"), "100", Some(40_000)),
            "a navigation that never lands gets one more try after 40 s"
        );
        assert!(
            !error_page_reload_due(Some("100"), "200", Some(4_999)),
            "a new error document still honours the 5 s gap"
        );
        assert!(
            error_page_reload_due(Some("100"), "200", Some(5_000)),
            "a brand-new error document reloads without waiting 40 s"
        );
        // the probe only matches Chromium's own error document and identifies it by timeOrigin
        assert!(ERROR_PAGE_ORIGIN_SCRIPT.contains(concat!("location.protocol === 'chrome-", "error:'")));
        assert!(ERROR_PAGE_ORIGIN_SCRIPT.contains(concat!("document.getElementById('main-frame-", "error')")));
        assert!(ERROR_PAGE_ORIGIN_SCRIPT.contains("classList.contains('neterror')"));
        assert!(ERROR_PAGE_ORIGIN_SCRIPT.contains("String(performance.timeOrigin)"));
        assert!(!ERROR_PAGE_ORIGIN_SCRIPT.contains("textarea"));
        let src = include_str!("theater_cmds.rs");
        let i_sig = src
            .find(concat!(
                "pub(crate) async fn wait_for_composer(win: &WebviewWindow, ",
                "timeout_ms: u64, url: &str) -> bool {"
            ))
            .unwrap();
        let body = &src[i_sig..];
        let i_composer = body.find(concat!("eval_value(win, HAS_COMPOSER_", "SCRIPT, 2_000)")).unwrap();
        let i_empty = body.find(concat!("if !url.", "is_empty() {")).unwrap();
        let i_origin = body.find(concat!("eval_value(win, ERROR_PAGE_ORIGIN_", "SCRIPT, 2_000)")).unwrap();
        let i_due = body
            .find(concat!("error_page_reload_due(last_origin.", "as_deref(), &origin, since_last_ms)"))
            .unwrap();
        let i_parse = body.find(concat!("if let Ok(parsed) = url.parse::<tauri::", "Url>() {")).unwrap();
        let i_stamp = body.find(concat!("last_origin = Some(", "origin);")).unwrap();
        let i_reload_stamp = body.find(concat!("last_reload = Some(tokio::time::Instant::", "now());")).unwrap();
        let i_nav = body.find(concat!("let _ = win.navigate(", "parsed);")).unwrap();
        assert!(
            i_composer < i_empty
                && i_empty < i_origin
                && i_origin < i_due
                && i_due < i_parse
                && i_parse < i_reload_stamp
                && i_reload_stamp < i_stamp
                && i_stamp < i_nav,
            "composer -> no-reload guard -> origin probe -> due -> parse -> stamp time+origin -> navigate"
        );
        assert!(body[..i_due].contains(concat!("let mut last_origin: Option<String> = ", "None;")));
        assert!(body[..i_due].contains("!origin.is_empty()"), "a real page (empty origin) never triggers a reload");
        // every caller hands wait_for_composer a url: 5 calls here, 2 in bot_cmds
        assert!(src.contains(concat!("Ok(wait_for_composer(&win", ", timeout_ms.unwrap_or(12_000), ", "&url).await)")));
        assert!(src.contains(concat!("if !wait_for_composer(&win", ", BROADCAST_COMPOSER_", "TIMEOUT_MS, &target.url).await {")));
        assert!(src.contains(concat!("if !wait_for_composer(&win", ", HANDOFF_COMPOSER_", "TIMEOUT_MS, &target.url).await {")));
        // side-chat waits never reload: that would land on the main chat and post there
        assert!(src.contains(concat!("SIDE_CHAT_COMPOSER_", "TIMEOUT_MS, NO_RELOAD_URL).await;")));
        assert!(!src.contains(concat!("SIDE_CHAT_COMPOSER_", "TIMEOUT_MS, &target.url")));
        let bot = include_str!("bot_cmds.rs");
        assert!(bot.contains(concat!("if !wait_for_composer(&win", ", FIRST_COMPOSER_", "TIMEOUT_MS, &account.url).await {")));
        assert!(bot.contains(concat!("SIDE_CHAT_COMPOSER_", "TIMEOUT_MS, NO_RELOAD_URL).await;")));
        assert!(!bot.contains(concat!("SIDE_CHAT_COMPOSER_", "TIMEOUT_MS, &account.url")));
    }

    #[test]
    fn open_new_side_chat_guards_empty_side_chat_and_retries_pending() {
        // 2026-12-22 live DOM: /thread/new is an empty new side chat (新旁聊 header, no trigger /
        // panel / compose left), so open_new_side_chat must answer true from Electron's guard
        // before the script loop; a visible panel whose entry has not rendered returns 'pending'
        // and is polled until the deadline (Electron's clickPanelNewSideChat, follow-up #4:
        // 2 s budget / 150 ms step, at most one trigger click) instead of a fixed attempt count.
        assert_eq!(SIDE_CHAT_PANEL_WAIT_MS, 2_000);
        assert_eq!(SIDE_CHAT_POLL_MS, 150);
        let src = include_str!("theater_cmds.rs");
        assert!(!src.contains(concat!("SIDE_CHAT_MAX_", "ATTEMPTS")));
        let i_fn = src
            .find(concat!("pub(crate) async fn open_new_side_", "chat(win: &WebviewWindow) -> bool {"))
            .unwrap();
        let body = &src[i_fn..];
        let i_empty = body
            .find(concat!("eval_value(win, IS_EMPTY_NEW_SIDE_", "CHAT_SCRIPT, 3_000)"))
            .unwrap();
        let i_reply = body.find(concat!("!has_reply(win).", "await")).unwrap();
        let i_loop = body
            .find(concat!("loop ", "{"))
            .expect("poll loop");
        let i_compose = body
            .find(concat!("Ok(Value::String(s)) if s == \"compose\" => return ", "true,"))
            .unwrap();
        let i_trigger = body
            .find(concat!("Ok(Value::String(s)) if s == \"trigger\" => ", "{"))
            .unwrap();
        let i_pending = body
            .find(concat!("Ok(Value::String(s)) if s == \"pending\" => ", "{"))
            .unwrap();
        let i_deadline = body
            .find(concat!("if tokio::time::Instant::now() >= ", "due {"))
            .expect("pending branch checks the deadline");
        let i_poll = body
            .find(concat!("SIDE_CHAT_POLL_", "MS)).await;"))
            .expect("poll step");
        let i_none = body.find(concat!("_ => return ", "false,")).unwrap();
        assert!(
            i_empty < i_reply
                && i_reply < i_loop
                && i_loop < i_compose
                && i_compose < i_trigger
                && i_trigger < i_pending
                && i_pending < i_deadline
                && i_deadline < i_poll
                && i_poll < i_none,
            "empty-header guard -> loop -> compose -> trigger -> pending -> deadline -> poll -> none"
        );
        assert!(body[..i_loop].contains(concat!("Ok(Value::Bool(", "true))")));
        // one trigger click at most, then the settle and the 2 s deadline (Electron: 380 ms
        // settle, then clickPanelNewSideChat's deadline)
        let i_once = body
            .find(concat!("if clicked_trigger ", "{"))
            .expect("one trigger click guard");
        let i_set = body
            .find(concat!("clicked_trigger = ", "true;"))
            .expect("clicked_trigger flag set");
        let i_settle = body.find(concat!("SIDE_CHAT_SETTLE_", "MS)).await;")).unwrap();
        let i_wait = body
            .find(concat!("SIDE_CHAT_PANEL_", "WAIT_MS),"))
            .expect("deadline set after the trigger settle");
        assert!(
            i_trigger < i_once
                && i_once < i_set
                && i_set < i_settle
                && i_settle < i_wait
                && i_wait < i_pending,
            "trigger: clicked_trigger guard -> set -> settle -> deadline -> pending"
        );
        assert!(body[i_once..i_set].contains(concat!("return ", "false;")));
        let i_helper = src
            .find(concat!("async fn has_reply(win: &WebviewWindow) -> ", "bool {"))
            .unwrap();
        assert!(
            src[i_helper..].contains(concat!("extract_last_reply_script(", "400)")),
            "Electron parity: extractLastAssistantReply(wc, 400)"
        );
    }
}
