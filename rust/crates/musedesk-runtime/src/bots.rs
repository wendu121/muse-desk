//! Bot CRUD on top of `musedesk_core::store::Store` (`bots.json`).
//!
//! A Bot is a 1:1 role card bound to one account (see DESIGN-bot-project.md §1).
//! Everything here is synchronous file I/O so the executor and the Tauri shell share it.

use musedesk_core::domain::{Bot, BotRole};
use musedesk_core::store::Store;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

pub fn new_bot_id(now_ms: i64) -> String {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("bot-{now_ms:x}-{n:x}")
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BotDraft {
    pub account_id: String,
    pub name: String,
    #[serde(default)]
    pub role: Option<BotRole>,
    #[serde(default)]
    pub role_card: String,
    #[serde(default)]
    pub output_format: String,
    #[serde(default)]
    pub private_memory: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BotPatch {
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub role: Option<BotRole>,
    #[serde(default)]
    pub role_card: Option<String>,
    #[serde(default)]
    pub output_format: Option<String>,
    #[serde(default)]
    pub private_memory: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

fn validate(bot: &Bot) -> Result<(), String> {
    if bot.account_id.trim().is_empty() {
        return Err("bot.accountId is required".to_string());
    }
    if bot.name.trim().is_empty() {
        return Err("bot.name is required".to_string());
    }
    Ok(())
}

pub fn list_bots(store: &Store) -> Result<Vec<Bot>, String> {
    store.load_bots().map_err(|e| e.to_string())
}

pub fn create_bot(store: &Store, draft: BotDraft, now_ms: i64) -> Result<Bot, String> {
    let mut bots = list_bots(store)?;
    let bot = Bot {
        id: new_bot_id(now_ms),
        account_id: draft.account_id.trim().to_string(),
        name: draft.name.trim().to_string(),
        role: draft.role.unwrap_or(BotRole::Worker),
        role_card: draft.role_card,
        output_format: draft.output_format,
        private_memory: draft.private_memory,
        enabled: true,
        created_at: now_ms,
        updated_at: now_ms,
    };
    validate(&bot)?;
    bots.push(bot.clone());
    store.save_bots(&bots).map_err(|e| e.to_string())?;
    Ok(bot)
}

pub fn update_bot(store: &Store, id: &str, patch: BotPatch, now_ms: i64) -> Result<Bot, String> {
    let mut bots = list_bots(store)?;
    let bot = bots
        .iter_mut()
        .find(|b| b.id == id)
        .ok_or_else(|| format!("unknown bot: {id}"))?;
    if let Some(account_id) = patch.account_id {
        bot.account_id = account_id.trim().to_string();
    }
    if let Some(name) = patch.name {
        bot.name = name.trim().to_string();
    }
    if let Some(role) = patch.role {
        bot.role = role;
    }
    if let Some(role_card) = patch.role_card {
        bot.role_card = role_card;
    }
    if let Some(output_format) = patch.output_format {
        bot.output_format = output_format;
    }
    if let Some(private_memory) = patch.private_memory {
        bot.private_memory = private_memory;
    }
    if let Some(enabled) = patch.enabled {
        bot.enabled = enabled;
    }
    bot.updated_at = now_ms;
    validate(bot)?;
    let updated = bot.clone();
    store.save_bots(&bots).map_err(|e| e.to_string())?;
    Ok(updated)
}

/// Removes the bot. Returns `false` when the id was unknown.
pub fn delete_bot(store: &Store, id: &str) -> Result<bool, String> {
    let mut bots = list_bots(store)?;
    let before = bots.len();
    bots.retain(|b| b.id != id);
    let removed = bots.len() != before;
    if removed {
        store.save_bots(&bots).map_err(|e| e.to_string())?;
    }
    Ok(removed)
}
