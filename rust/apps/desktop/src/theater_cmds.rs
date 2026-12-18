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
    DISPATCH_ENTER_SCRIPT, FALLBACK_CLICK_SEND_SCRIPT, HAS_COMPOSER_SCRIPT, NEW_SIDE_CHAT_SCRIPT,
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

/// Polls `HAS_COMPOSER_SCRIPT` every 250 ms until the composer shows up or the budget expires.
pub(crate) async fn wait_for_composer(win: &WebviewWindow, timeout_ms: u64) -> bool {
    let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        if let Ok(Value::Bool(true)) = eval_value(win, HAS_COMPOSER_SCRIPT, 2_000).await {
            return true;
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

/// Opens a new side chat: `NEW_SIDE_CHAT_SCRIPT` returns `compose` (done), `trigger` (menu just
/// opened — wait and retry) or `none`.
pub(crate) async fn open_new_side_chat(win: &WebviewWindow) -> bool {
    for _ in 0..3 {
        match eval_value(win, NEW_SIDE_CHAT_SCRIPT, 3_000).await {
            Ok(Value::String(s)) if s == "compose" => return true,
            Ok(Value::String(s)) if s == "trigger" => {
                tokio::time::sleep(Duration::from_millis(SIDE_CHAT_SETTLE_MS)).await;
            }
            _ => return false,
        }
    }
    false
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
    account_id: String,
    timeout_ms: Option<u64>,
) -> Result<bool, String> {
    let win = account_window(&app, &account_id)?;
    Ok(wait_for_composer(&win, timeout_ms.unwrap_or(12_000)).await)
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
        if !wait_for_composer(&win, BROADCAST_COMPOSER_TIMEOUT_MS).await {
            results.push(BroadcastTargetResult::fail(&target.id, ERR_COMPOSER_NOT_READY));
            continue;
        }
        if plan.open_new_side_chat && is_muse_host(&target.url) {
            open_new_side_chat(&win).await;
            tokio::time::sleep(Duration::from_millis(SIDE_CHAT_SETTLE_MS)).await;
            wait_for_composer(&win, SIDE_CHAT_COMPOSER_TIMEOUT_MS).await;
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
    if !wait_for_composer(&win, HANDOFF_COMPOSER_TIMEOUT_MS).await {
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
        wait_for_composer(&win, SIDE_CHAT_COMPOSER_TIMEOUT_MS).await;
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
