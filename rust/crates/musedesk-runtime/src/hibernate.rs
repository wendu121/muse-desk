use crate::account::Account;
use std::collections::{BTreeMap, BTreeSet};

/// Chooses which currently-live accounts to hibernate so that
/// `live <= max_active`.
///
/// Rules (mirrors Electron `autoHibernateMinutes` / `maxActiveAccounts` intent):
/// - the currently active account is never chosen
/// - pinned accounts are never chosen
/// - least recently used accounts are chosen first; ties broken by id for determinism
pub fn choose_victims(
    accounts: &[Account],
    last_active: &BTreeMap<String, i64>,
    live_ids: &[String],
    active_id: Option<&str>,
    max_active: usize,
) -> Vec<String> {
    let max = max_active.max(1);
    if live_ids.len() <= max {
        return Vec::new();
    }
    let overflow = live_ids.len() - max;
    let mut candidates: Vec<(&Account, i64)> = accounts
        .iter()
        .filter(|a| live_ids.iter().any(|l| l == &a.id))
        .filter(|a| !a.pinned)
        .filter(|a| Some(a.id.as_str()) != active_id)
        .map(|a| (a, last_active.get(&a.id).copied().unwrap_or(0)))
        .collect();
    candidates.sort_by(|x, y| x.1.cmp(&y.1).then_with(|| x.0.id.cmp(&y.0.id)));
    candidates
        .into_iter()
        .take(overflow)
        .map(|(a, _)| a.id.clone())
        .collect()
}

/// Ids that `hibernateGroup` should put to sleep (mirrors Electron `viewManager.hibernateGroup`):
/// accounts whose trimmed group equals the trimmed `group` (`""` = ungrouped), skipping accounts
/// already hibernated, pinned accounts and the active account.
pub fn hibernate_group_targets(
    accounts: &[Account],
    hibernated: &BTreeSet<String>,
    active_id: Option<&str>,
    group: &str,
) -> Vec<String> {
    let target = group.trim();
    accounts
        .iter()
        .filter(|a| a.group.as_deref().unwrap_or("").trim() == target)
        .filter(|a| !hibernated.contains(&a.id))
        .filter(|a| !a.pinned)
        .filter(|a| Some(a.id.as_str()) != active_id)
        .map(|a| a.id.clone())
        .collect()
}
