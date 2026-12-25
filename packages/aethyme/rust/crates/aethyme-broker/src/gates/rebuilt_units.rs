//! Counting units rebuilt after a prune.

use super::*;

/// The pruned-units record inside a managed cache: which units prunes
/// staged (the gate's own, or the storage worker's between gates), read
/// after the next gate's build to count the units it rebuilt.
pub(crate) const PRUNED_UNITS_MARKER: &str = ".aethyme-pruned-units";

/// After a gate's build: count the units the pruned-units record names that
/// cargo rebuilt with the very hash a prune removed (the prune misjudged
/// them as unused), then remove the record. Read after the build, not
/// before it: a prune the storage worker made between gates has had no
/// build yet when the next gate starts, so counting then always found
/// nothing. Returns how many were rebuilt (`None`: no record).
pub(crate) fn count_units_rebuilt_after_prune(directory: &Path) -> Option<u64> {
    let marker = directory.join(PRUNED_UNITS_MARKER);
    let text = std::fs::read_to_string(&marker).ok()?;
    let staged: Vec<String> = text
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    let rebuilt = crate::cargo_target_prune::rebuilt_units(directory, &staged);
    crate::phase_telemetry::attach(
        "managed_cache_prune",
        serde_json::json!({"rebuilt_after_previous_prune": rebuilt}),
    );
    for _ in 0..rebuilt {
        crate::phase_telemetry::add(
            "managed_cache_prune_rebuilt_unit",
            std::time::Duration::ZERO,
        );
    }
    crate::warn_unrecorded(
        "remove the pruned-units record",
        std::fs::remove_file(&marker),
    );
    Some(rebuilt)
}

/// Add `staged` to the pruned-units record of the cache at `directory`
/// (one unit per line), keeping what an earlier prune recorded and no build
/// has counted yet.
pub(crate) fn append_pruned_units(directory: &Path, staged: &[String]) {
    let marker = directory.join(PRUNED_UNITS_MARKER);
    let mut lines: Vec<String> = std::fs::read_to_string(&marker)
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    lines.extend(staged.iter().cloned());
    crate::warn_unrecorded(
        "record the pruned units",
        std::fs::write(&marker, lines.join("\n")),
    );
}
