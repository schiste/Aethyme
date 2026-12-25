//! The markers in force once the default branch is read.

use super::*;

/// The markers a strip pass honours and whether the tip could be read.
pub(crate) struct EffectiveVenvMarkers {
    pub(crate) names: Vec<String>,
    /// The tip was read (or held no usable declaration); `false` after a Git
    /// failure or timeout, when `names` may be missing tip markers.
    pub(crate) tip_read: bool,
}

/// The markers a strip pass honours: [`venv_markers`] (the primary
/// checkout's config) united with those declared on the default branch's
/// tip ([`tip_venv_markers`]).
///
/// Merged policy is authoritative: the tip can only add markers, and a local
/// edit of the checkout's config can never remove one the default branch
/// declares. The tip is read once per worker run (shared by every pass and
/// thread through the run's `[cleanup]` source, read on the first caller's
/// thread so its Git deadline applies); outside a run each call reads it
/// once. Counts the distinct markers only the tip declared as
/// `checkout_strip_venv_markers_from_integration`, and a failed read as
/// `checkout_strip_venv_markers_tip_read_failed`, each once per run (once
/// per command outside a run).
pub(crate) fn effective_venv_markers_checked(main_root: &Path) -> EffectiveVenvMarkers {
    let mut names = venv_markers(main_root);
    let (tip, first) =
        crate::cleanup_config::tip_venv_markers_once(main_root, || tip_venv_markers(main_root));
    let tip_read = tip.is_ok();
    if !tip_read && first {
        crate::phase_telemetry::add(
            "checkout_strip_venv_markers_tip_read_failed",
            std::time::Duration::ZERO,
        );
    }
    for name in tip.unwrap_or_default() {
        if !names.contains(&name) {
            if first {
                crate::phase_telemetry::add(
                    "checkout_strip_venv_markers_from_integration",
                    std::time::Duration::ZERO,
                );
            }
            names.push(name);
        }
    }
    EffectiveVenvMarkers { names, tip_read }
}

/// [`effective_venv_markers_checked`]'s names.
pub(crate) fn effective_venv_markers(main_root: &Path) -> Vec<String> {
    effective_venv_markers_checked(main_root).names
}

/// Whether `markers` holds a name `stored` (the set a strip memo was written
/// under) lacks. Only a gained marker makes the strip keep less, so only it
/// sends remembered sessions back to be judged; a lost one (a failed tip
/// read, a removed declaration) only makes the strip keep more.
pub(crate) fn venv_markers_gained(stored: &[String], markers: &[String]) -> bool {
    markers.iter().any(|name| !stored.contains(name))
}

/// The sorted names a strip memo records.
pub(crate) fn venv_markers_record(markers: &[String]) -> Vec<String> {
    let mut names = markers.to_vec();
    names.sort();
    names.dedup();
    names
}
