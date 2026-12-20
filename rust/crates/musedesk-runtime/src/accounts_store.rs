use crate::account::{
    normalize_url, validate_account, Account, AccountDraft, AccountPatch, UserAgentMode,
};
use musedesk_core::store::atomic_write;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub fn default_max_active() -> usize {
    3
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BookSettings {
    #[serde(default)]
    pub active_account_id: Option<String>,
    #[serde(default = "default_max_active")]
    pub max_active_accounts: usize,
    #[serde(default)]
    pub global_proxy_url: String,
}

impl Default for BookSettings {
    fn default() -> Self {
        Self {
            active_account_id: None,
            max_active_accounts: default_max_active(),
            global_proxy_url: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AccountBook {
    pub schema_version: u32,
    #[serde(default)]
    pub accounts: Vec<Account>,
    #[serde(default)]
    pub settings: BookSettings,
}

impl Default for AccountBook {
    fn default() -> Self {
        Self {
            schema_version: 1,
            accounts: Vec::new(),
            settings: BookSettings::default(),
        }
    }
}

pub struct AccountStore {
    path: PathBuf,
}

impl AccountStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(&self) -> io::Result<AccountBook> {
        if !self.path.exists() {
            return Ok(AccountBook::default());
        }
        let text = fs::read_to_string(&self.path)?;
        serde_json::from_str(&text)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))
    }

    pub fn save(&self, book: &AccountBook) -> io::Result<()> {
        let text = serde_json::to_string_pretty(book)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
        atomic_write(&self.path, text.as_bytes())
    }
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

pub fn new_account_id(now_ms: i64) -> String {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("acct-{now_ms:x}-{n:x}")
}

/// Validates the draft, builds an `Account` and appends it to the book.
pub fn create_account(
    book: &mut AccountBook,
    draft: AccountDraft,
    now_ms: i64,
) -> Result<Account, String> {
    let url = normalize_url(&draft.url)?;
    let name = if draft.name.trim().is_empty() {
        url.clone()
    } else {
        draft.name.trim().to_string()
    };
    let account = Account {
        id: new_account_id(now_ms),
        name,
        url,
        color: draft
            .color
            .map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty())
            .unwrap_or_else(|| "sage".to_string()),
        note: draft.note.unwrap_or_default(),
        group: draft
            .group
            .map(|g| g.trim().to_string())
            .filter(|g| !g.is_empty()),
        pinned: draft.pinned.unwrap_or(false),
        proxy_url: draft.proxy_url.unwrap_or_default(),
        user_agent_mode: draft.user_agent_mode.unwrap_or(UserAgentMode::Auto),
        custom_user_agent: draft.custom_user_agent.unwrap_or_default(),
        zoom_factor: draft.zoom_factor.unwrap_or(1.0),
        muted: draft.muted.unwrap_or(false),
        created_at: now_ms,
    };
    validate_account(&account)?;
    // validate proxy early so a bad value is rejected at creation time
    crate::account::resolve_proxy(&account.proxy_url)?;
    book.accounts.push(account.clone());
    Ok(account)
}

pub fn update_account(
    book: &mut AccountBook,
    id: &str,
    patch: AccountPatch,
) -> Result<Account, String> {
    let idx = book
        .accounts
        .iter()
        .position(|a| a.id == id)
        .ok_or_else(|| format!("unknown account: {id}"))?;
    // Work on a clone and only commit after validation: a rejected patch (bad url / color /
    // zoom / proxy) must leave the stored account exactly as it was.
    let mut account = book.accounts[idx].clone();
    if let Some(name) = patch.name {
        account.name = name.trim().to_string();
    }
    if let Some(url) = patch.url {
        account.url = normalize_url(&url)?;
    }
    if let Some(color) = patch.color {
        account.color = color.trim().to_string();
    }
    if let Some(note) = patch.note {
        account.note = note;
    }
    if let Some(group) = patch.group {
        let g = group.trim();
        account.group = if g.is_empty() { None } else { Some(g.to_string()) };
    }
    if let Some(pinned) = patch.pinned {
        account.pinned = pinned;
    }
    if let Some(proxy) = patch.proxy_url {
        account.proxy_url = proxy;
    }
    if let Some(mode) = patch.user_agent_mode {
        account.user_agent_mode = mode;
    }
    if let Some(ua) = patch.custom_user_agent {
        account.custom_user_agent = ua;
    }
    if let Some(muted) = patch.muted {
        account.muted = muted;
    }
    if let Some(zoom) = patch.zoom_factor {
        account.zoom_factor = zoom;
    }
    validate_account(&account)?;
    crate::account::resolve_proxy(&account.proxy_url)?;
    book.accounts[idx] = account.clone();
    Ok(account)
}

/// Reorders the book to follow `ordered_ids` (mirrors Electron `store.reorderAccounts`): listed
/// accounts come first in that order, unlisted accounts keep their relative order at the end,
/// and unknown or repeated ids are ignored.
pub fn reorder_accounts(book: &mut AccountBook, ordered_ids: &[String]) {
    let mut pool = std::mem::take(&mut book.accounts);
    let mut out = Vec::with_capacity(pool.len());
    for id in ordered_ids {
        if let Some(pos) = pool.iter().position(|a| &a.id == id) {
            out.push(pool.remove(pos));
        }
    }
    out.append(&mut pool);
    book.accounts = out;
}

/// Removes the account and clears the active pointer if it pointed at it.
pub fn delete_account(book: &mut AccountBook, id: &str) -> bool {
    let before = book.accounts.len();
    book.accounts.retain(|a| a.id != id);
    let removed = book.accounts.len() != before;
    if removed && book.settings.active_account_id.as_deref() == Some(id) {
        book.settings.active_account_id = None;
    }
    removed
}
