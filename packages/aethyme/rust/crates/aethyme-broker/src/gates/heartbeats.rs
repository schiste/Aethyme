//! Heartbeats and lease names.

use super::*;

pub(crate) fn heartbeat_interval() -> Duration {
    let seconds = std::env::var("AETHYME_GATE_HEARTBEAT_SECS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|seconds| *seconds > 0)
        .unwrap_or(30);
    Duration::from_secs(seconds)
}

/// Directory holding pidfiles for in-flight gate runs, enabling
/// cross-process cancellation without a daemon. One file per running
/// gate: `<session>-<gate>.pid` containing
/// `<pgid> <tree_hash> <pid> <start_time>`. Readers need only the first two
/// fields, so older pidfiles (`<pgid> <tree_hash>`) still parse.
pub(crate) fn running_dir(main_root: &Path) -> PathBuf {
    main_root.join(".aethyme/run/gates")
}

/// The host resource lease a gate holds for as long as it uses its managed
/// cache. `gc` names the same lease to prove no gate is using an entry before
/// removing it, so the two must never spell it differently (#295).
pub(crate) fn managed_cache_lease_name(repository: &str, key: &str) -> String {
    format!("aethyme-gate-cache:{repository}:{key}")
}
