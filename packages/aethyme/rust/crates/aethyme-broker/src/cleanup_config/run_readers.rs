//! Reading the configuration inside a run.

use super::*;

/// The `.aethyme/config` text every `[cleanup]` reader parses, as TOML, with
/// the path (or label) it came from: the default branch when a worker run
/// resolved it so, the primary checkout's working copy otherwise (exactly
/// [`aethyme_config::read_config_toml`]). Only the `[cleanup]` table may be
/// read from it. A working copy changed since the resolution is read for
/// the rest of the run.
pub(crate) fn cleanup_config_toml(
    main_root: &Path,
) -> Result<Option<(PathBuf, String)>, aethyme_config::ConfigSourceError> {
    if let Some(run) = installed_for(main_root)
        && let CleanupConfigSource::DefaultBranch { text, label } = &run.resolution.source
        && !run.working_copy_changed(main_root)
    {
        return Ok(text.as_ref().map(|text| (label.clone(), text.clone())));
    }
    aethyme_config::read_config_toml(&main_root.join(aethyme_config::CONFIG_DIR), "config")
}

/// The default branch tip's `venv_markers` (`Err` when the read failed), read once per worker run: the
/// first caller runs `read` on its own thread (so its thread-local Git
/// deadline applies) and every later caller, on any thread, shares the
/// answer. The flag is `true` for the one caller that should count the
/// result in the phase metrics. Outside a run nothing is shared: every call
/// reads, and counts.
pub(crate) fn tip_venv_markers_once(
    main_root: &Path,
    read: impl FnOnce() -> Result<Vec<String>, ()>,
) -> (Result<Vec<String>, ()>, bool) {
    let Some(run) = installed_for(main_root) else {
        return (read(), true);
    };
    let markers = run.tip_venv_markers.get_or_init(read).clone();
    let first = !run.tip_venv_markers_counted.swap(true, Ordering::AcqRel);
    (markers, first)
}
