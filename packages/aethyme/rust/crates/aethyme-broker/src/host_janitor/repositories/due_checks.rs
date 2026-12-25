//! Whether a repository is due for service.

use super::*;

/// Repositories whose own scheduled service recently finished a sweep. A
/// service that stopped, or that records an error on every tick, does not
/// exempt its repository.
pub fn served_by_own_service(services: &Path, now_ms: u64) -> BTreeSet<PathBuf> {
    let read = |path: PathBuf| -> Option<serde_json::Value> {
        serde_json::from_slice(&std::fs::read(path).ok()?).ok()
    };
    std::fs::read_dir(services)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let last = read(entry.path().join("last-pass.json"))?;
            let swept = matches!(
                last["outcome"].as_str(),
                Some("sweep_complete" | "sweep_paused")
            );
            let finished = last["finished_at_unix_ms"].as_u64()?;
            if !swept || now_ms.saturating_sub(finished) >= OWN_SERVICE_FRESH_MS {
                return None;
            }
            Some(PathBuf::from(
                read(entry.path().join("plan.json"))?["repository"].as_str()?,
            ))
        })
        .collect()
}

/// Who is due, longest-waiting first: every 6 hours, hourly when disk space
/// is low, on every tick when it is critical. A turn recorded in the future
/// (the clock went back) is due.
pub fn due(
    repositories: Vec<PathBuf>,
    own_service: &BTreeSet<PathBuf>,
    served: &BTreeMap<PathBuf, u64>,
    tier: Tier,
    now_ms: u64,
) -> Vec<PathBuf> {
    let interval_ms: u64 = match tier {
        Tier::Routine => 6 * 60 * 60 * 1000,
        Tier::Low => 60 * 60 * 1000,
        Tier::Critical => 0,
    };
    let last = |path: &PathBuf| served.get(path).copied().unwrap_or(0);
    let mut due: Vec<PathBuf> = repositories
        .into_iter()
        .filter(|path| !own_service.contains(path))
        .filter(|path| last(path) > now_ms || now_ms - last(path) >= interval_ms)
        .collect();
    due.sort_by_key(|path| (last(path), path.clone()));
    due
}
