//! # musedesk-core
//!
//! Pure domain core for the MuseDesk Bot / Project / Graph engine.
//!
//! Layering (see `DESIGN-bot-project.md` §14):
//! - `domain`   : data model (Bot / Project / Graph / Task / Artifact / Event)
//! - `graph`    : graph validation, topological order, pure `reduce_graph` reducer, content-hash cache key
//! - `pool`     : multi-account worker pool routing (affinity -> readiness -> score -> fanout)
//! - `contract` : output contract parser (`## ARTIFACT` block -> status / files / diff / body)
//! - `catalog`  : node palette catalog (labels, ports, default config, executability)
//! - `prompt`   : prompt assembly with layered truncation
//! - `store`    : JSON project store (atomic writes, jsonl event/task logs, artifacts)
//!
//! Everything except `store` is side-effect free and testable without Electron/Tauri.

pub mod catalog;
pub mod contract;
pub mod domain;
pub mod graph;
pub mod pool;
pub mod prompt;
pub mod store;
