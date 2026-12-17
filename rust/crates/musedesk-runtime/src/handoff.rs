//! Port of `ViewManager.handoffConversation` (electron/viewManager.ts) — the pure planning part.
//!
//! Electron validated the request, activated the target account, waited for the composer,
//! optionally opened a new side chat, injected the text and finally put the source account on
//! cooldown. The validation/planning lives here (testable); the DOM steps live in the Tauri shell
//! and reuse `crate::theater` scripts.

use crate::account::Account;
use serde::{Deserialize, Serialize};

/// Composer wait budget for a handoff (Electron: `waitForComposerReady(wc, 15_000)`).
pub const HANDOFF_COMPOSER_TIMEOUT_MS: u64 = 15_000;
/// After clicking "new side chat", how long the UI is given before re-checking the composer.
pub const SIDE_CHAT_SETTLE_MS: u64 = 450;
/// Composer wait after a new side chat was opened (Electron: 4000).
pub const SIDE_CHAT_COMPOSER_TIMEOUT_MS: u64 = 4_000;
/// Activity-tracker boost window applied to the target account after a handoff/broadcast.
pub const WATCH_BOOST_MS: i64 = 90_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HandoffRequest {
    pub source_account_id: String,
    pub target_account_id: String,
    pub text: String,
    #[serde(default)]
    pub auto_send: bool,
    #[serde(default)]
    pub open_new_side_chat: bool,
    #[serde(default)]
    pub source_cooldown_minutes: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum HandoffError {
    SourceMissing,
    TargetMissing,
    EmptyText,
}

impl HandoffError {
    /// zh / en messages, same wording as the Electron implementation.
    pub fn message(&self) -> &'static str {
        match self {
            HandoffError::SourceMissing | HandoffError::TargetMissing => "源账号或目标账号不存在",
            HandoffError::EmptyText => "接力内容不能为空",
        }
    }
}

impl std::fmt::Display for HandoffError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for HandoffError {}

/// A validated handoff ready to be executed against the target webview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandoffPlan {
    pub source_account_id: String,
    pub target_account_id: String,
    pub target_name: String,
    /// Trimmed text to inject.
    pub text: String,
    pub auto_send: bool,
    pub open_new_side_chat: bool,
    /// Source account cooldown in milliseconds (`None` when not requested).
    pub source_cooldown_ms: Option<u64>,
}

impl HandoffPlan {
    /// Whether the target's activity tracker should get the boost window.
    pub fn boosts_target_watch(&self) -> bool {
        self.auto_send
    }

    /// `watchBoostUntil` value for the target tracker (Electron: `Date.now() + 90_000`).
    pub fn watch_boost_until(&self, now_ms: i64) -> Option<i64> {
        self.boosts_target_watch().then(|| now_ms + WATCH_BOOST_MS)
    }
}

/// Validates a handoff request against the account book and builds the execution plan.
pub fn plan_handoff(accounts: &[Account], req: &HandoffRequest) -> Result<HandoffPlan, HandoffError> {
    let source = accounts
        .iter()
        .find(|a| a.id == req.source_account_id)
        .ok_or(HandoffError::SourceMissing)?;
    let target = accounts
        .iter()
        .find(|a| a.id == req.target_account_id)
        .ok_or(HandoffError::TargetMissing)?;

    let text = req.text.trim();
    if text.is_empty() {
        return Err(HandoffError::EmptyText);
    }

    Ok(HandoffPlan {
        source_account_id: source.id.clone(),
        target_account_id: target.id.clone(),
        target_name: target.name.clone(),
        text: text.to_string(),
        auto_send: req.auto_send,
        open_new_side_chat: req.open_new_side_chat,
        source_cooldown_ms: req
            .source_cooldown_minutes
            .filter(|m| *m > 0)
            .map(|m| m as u64 * 60_000),
    })
}
