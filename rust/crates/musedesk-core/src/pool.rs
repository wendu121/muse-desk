use crate::domain::Id;
use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

fn default_fanout() -> u32 {
    1
}

/// Capability profile of one worker (Bot bound to an Account).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WorkerProfile {
    pub bot_id: Id,
    pub account_id: Id,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub strengths: Vec<String>,
    #[serde(default)]
    pub tasks_done: u32,
    #[serde(default)]
    pub tasks_failed: u32,
    #[serde(default)]
    pub avg_latency_ms: u64,
    #[serde(default)]
    pub last_used_at: i64,
    #[serde(default)]
    pub cooldown_until: Option<i64>,
    #[serde(default)]
    pub auth_expired: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Affinity key of the conversation thread currently pinned to this worker.
    #[serde(default)]
    pub session_key: Option<String>,
}

impl WorkerProfile {
    pub fn new(bot_id: &str, account_id: &str) -> Self {
        Self {
            bot_id: bot_id.to_string(),
            account_id: account_id.to_string(),
            model: None,
            strengths: Vec::new(),
            tasks_done: 0,
            tasks_failed: 0,
            avg_latency_ms: 0,
            last_used_at: 0,
            cooldown_until: None,
            auth_expired: false,
            enabled: true,
            session_key: None,
        }
    }

    pub fn success_rate(&self) -> f64 {
        let total = self.tasks_done + self.tasks_failed;
        if total == 0 {
            0.5
        } else {
            self.tasks_done as f64 / total as f64
        }
    }

    pub fn is_ready(&self, now: i64) -> bool {
        self.enabled && !self.auth_expired && self.cooldown_until.map_or(true, |c| c <= now)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PoolConfig {
    #[serde(default)]
    pub pool_id: String,
    #[serde(default = "default_fanout")]
    pub fanout: u32,
    #[serde(default)]
    pub require_strength: Option<String>,
    #[serde(default)]
    pub affinity_key: Option<String>,
}

impl Default for PoolConfig {
    fn default() -> Self {
        Self {
            pool_id: String::new(),
            fanout: 1,
            require_strength: None,
            affinity_key: None,
        }
    }
}

/// Lower is better.
pub fn score(w: &WorkerProfile, now: i64, strength: Option<&str>) -> f64 {
    let mut s = (1.0 - w.success_rate()) * 100.0;
    if let Some(req) = strength {
        if !w.strengths.iter().any(|x| x == req) {
            s += 50.0;
        }
    }
    if w.last_used_at > 0 && now - w.last_used_at < 5 * 60_000 {
        s += 10.0;
    }
    s += (w.avg_latency_ms as f64 / 60_000.0) * 0.5;
    s
}

/// Picks the single best ready worker.
pub fn pick_worker(workers: &[WorkerProfile], cfg: &PoolConfig, now: i64) -> Option<Id> {
    pick_workers(workers, cfg, now).into_iter().next()
}

/// Picks up to `cfg.fanout` ready workers.
///
/// Order of decisions:
/// 1. readiness filter (enabled / not auth-expired / not cooling down)
/// 2. affinity: if `affinity_key` is set, only the worker pinned to that thread is
///    eligible (returns empty when it is missing/not ready — never silently breaks context)
/// 3. score ascending, ties broken by `bot_id` for determinism
pub fn pick_workers(workers: &[WorkerProfile], cfg: &PoolConfig, now: i64) -> Vec<Id> {
    let ready: Vec<&WorkerProfile> = workers.iter().filter(|w| w.is_ready(now)).collect();
    if ready.is_empty() {
        return Vec::new();
    }
    if let Some(key) = cfg.affinity_key.as_deref() {
        return ready
            .iter()
            .find(|w| w.session_key.as_deref() == Some(key))
            .map(|w| vec![w.bot_id.clone()])
            .unwrap_or_default();
    }
    let mut scored: Vec<(f64, &str, &WorkerProfile)> = ready
        .iter()
        .map(|w| {
            (
                score(w, now, cfg.require_strength.as_deref()),
                w.bot_id.as_str(),
                *w,
            )
        })
        .collect();
    scored.sort_by(|a, b| {
        a.0.partial_cmp(&b.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.1.cmp(b.1))
    });
    let n = cfg.fanout.max(1) as usize;
    scored
        .into_iter()
        .take(n)
        .map(|(_, _, w)| w.bot_id.clone())
        .collect()
}

/// Updates the profile after a task outcome.
pub fn record_outcome(w: &mut WorkerProfile, ok: bool, latency_ms: u64, now: i64) {
    if ok {
        w.tasks_done += 1;
    } else {
        w.tasks_failed += 1;
    }
    if w.avg_latency_ms == 0 {
        w.avg_latency_ms = latency_ms;
    } else {
        w.avg_latency_ms = (w.avg_latency_ms * 4 + latency_ms) / 5;
    }
    w.last_used_at = now;
}

/// Account-level circuit breaker: after 3 consecutive failures, cool down with exponential backoff.
/// Returns the new `cooldown_until` when the breaker trips.
pub fn trip_breaker(
    w: &mut WorkerProfile,
    consecutive_failures: u32,
    now: i64,
    base_ms: i64,
) -> Option<i64> {
    if consecutive_failures >= 3 {
        let shift = (consecutive_failures - 3).min(4);
        let backoff = base_ms.saturating_mul(1i64 << shift);
        let until = now + backoff;
        w.cooldown_until = Some(until);
        Some(until)
    } else {
        None
    }
}
