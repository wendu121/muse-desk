//! # musedesk-runtime
//!
//! Runtime-side (non-Tauri) logic for multi-account webviews:
//! - `account`        : `Account` model, validation, URL normalisation, UA / proxy resolution
//! - `accounts_store` : `accounts.json` persistence (atomic), id generation, draft -> account
//! - `view_spec`      : per-account `ViewSpec` (isolated `data_directory`, label, UA, proxy) + stage geometry math
//! - `hibernate`      : LRU hibernation policy (max active accounts, pinned / active protection)
//! - `theater`        : DOM scripts (ported byte-identically from electron/theater.ts) + conversation parsing/clipping
//! - `handoff`        : handoff request validation + plan (port of `handoffConversation` planning)
//! - `broadcast`      : broadcast target de-duplication + plan (port of `broadcastPrompt` planning)
//! - `extensions`     : shared Skills / MCP hub — audit prompt, reply parser, sync prompts
//! - `webdav`         : WebDAV URL normalisation + scrypt/AES-256-GCM sync envelope
//!
//! The Tauri app (`rust/apps/desktop`) is a thin shell over these functions so everything
//! here is covered by `cargo test` without a GUI.

pub mod account;
pub mod accounts_store;
pub mod bots;
pub mod broadcast;
pub mod executor;
pub mod extensions;
pub mod handoff;
pub mod hibernate;
pub mod projects;
pub mod site;
pub mod theater;
pub mod video;
pub mod view_spec;
pub mod webdav;
