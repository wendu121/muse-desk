//! Port of `ViewManager.broadcastPrompt` (electron/viewManager.ts) — the pure planning part.
//!
//! Electron trimmed the text, de-duplicated the target ids against the account book, optionally
//! enabled split view on the first two targets, then for each target: ensured a webview, waited
//! for the composer, optionally opened a new side chat, injected the text and pushed a
//! `BroadcastTargetResult`. Planning + result types live here; the DOM loop lives in the shell.

use crate::account::Account;
use serde::{Deserialize, Serialize};

/// Composer wait budget per target (Electron: `waitForComposerReady(wc, 12_000)`).
pub const BROADCAST_COMPOSER_TIMEOUT_MS: u64 = 12_000;
/// Pause between targets (Electron: `setTimeout(r, 150)`).
pub const BROADCAST_TARGET_GAP_MS: u64 = 150;

pub const ERR_ACCOUNT_MISSING: &str = "账号不存在";
pub const ERR_VIEW_DESTROYED: &str = "视图已销毁";
pub const ERR_COMPOSER_NOT_READY: &str = "页面输入框未就绪";
pub const ERR_SEND_FAILED: &str = "发送失败（未找到输入框）";

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BroadcastOptions {
    #[serde(default)]
    pub open_new_side_chat: bool,
    #[serde(default)]
    pub split_first_two: bool,
}

/// Electron `store.updateSplit({ enabled: true, primaryId, secondaryId, focusedPane: 'primary' })`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SplitPlan {
    pub primary_id: String,
    pub secondary_id: String,
    pub focused_pane: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BroadcastPlan {
    /// Trimmed text to inject into every target.
    pub text: String,
    /// Resolved targets, de-duplicated, in the caller's order.
    pub targets: Vec<Account>,
    pub open_new_side_chat: bool,
    /// Set when `split_first_two` was requested and at least two targets exist.
    pub split: Option<SplitPlan>,
    /// Ids that must not be hibernated while the broadcast runs (all targets).
    pub protected_ids: Vec<String>,
}

impl BroadcastPlan {
    pub fn target_ids(&self) -> Vec<String> {
        self.targets.iter().map(|a| a.id.clone()).collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BroadcastTargetResult {
    pub account_id: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl BroadcastTargetResult {
    pub fn ok(account_id: impl Into<String>) -> Self {
        Self {
            account_id: account_id.into(),
            ok: true,
            error: None,
        }
    }

    pub fn fail(account_id: impl Into<String>, error: impl Into<String>) -> Self {
        Self {
            account_id: account_id.into(),
            ok: false,
            error: Some(error.into()),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct BroadcastResult {
    pub results: Vec<BroadcastTargetResult>,
}

/// De-duplicates ids (order preserved) and drops ids that are not in the account book.
pub fn dedupe_targets(target_account_ids: &[String], accounts: &[Account]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in target_account_ids {
        if out.contains(id) {
            continue;
        }
        if accounts.iter().any(|a| &a.id == id) {
            out.push(id.clone());
        }
    }
    out
}

/// Validates + normalises a broadcast request. Returns `None` when there is nothing to send
/// (empty text or no existing target), which mirrors Electron returning `{ results: [] }`.
pub fn plan_broadcast(
    target_account_ids: &[String],
    accounts: &[Account],
    text: &str,
    options: BroadcastOptions,
) -> Option<BroadcastPlan> {
    let clean_text = text.trim();
    let ids = dedupe_targets(target_account_ids, accounts);
    if clean_text.is_empty() || ids.is_empty() {
        return None;
    }

    let targets: Vec<Account> = ids
        .iter()
        .filter_map(|id| accounts.iter().find(|a| &a.id == id).cloned())
        .collect();

    let split = if options.split_first_two && targets.len() >= 2 {
        Some(SplitPlan {
            primary_id: targets[0].id.clone(),
            secondary_id: targets[1].id.clone(),
            focused_pane: "primary".to_string(),
        })
    } else {
        None
    };

    Some(BroadcastPlan {
        text: clean_text.to_string(),
        protected_ids: targets.iter().map(|a| a.id.clone()).collect(),
        targets,
        open_new_side_chat: options.open_new_side_chat,
        split,
    })
}
