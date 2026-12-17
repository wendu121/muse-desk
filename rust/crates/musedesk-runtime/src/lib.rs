//! # musedesk-runtime
//!
//! Runtime-side (non-Tauri) logic for multi-account webviews:
//! - `account`        : `Account` model, validation, URL normalisation, UA / proxy resolution
//! - `accounts_store` : `accounts.json` persistence (atomic), id generation, draft -> account
//! - `view_spec`      : per-account `ViewSpec` (isolated `data_directory`, label, UA, proxy) + stage geometry math
//! - `hibernate`      : LRU hibernation policy (max active accounts, pinned / active protection)
//!
//! The Tauri app (`rust/apps/desktop`) is a thin shell over these functions so everything
//! here is covered by `cargo test` without a GUI.

pub mod account;
pub mod accounts_store;
pub mod hibernate;
pub mod view_spec;
