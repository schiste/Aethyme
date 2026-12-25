//! The state of the recovery archive bound.

use super::*;

/// What `repository`'s archive bound pass carries from one run to the
/// next, so a large backlog is worked through over several runs instead of
/// redone (or stalled on) every run. Paths are archive directories.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveBoundState {
    /// Sizes measured before. Only completed walks of archives the broker
    /// owns are kept; a failed walk is never recorded.
    #[serde(default)]
    pub sizes: BTreeMap<String, MeasuredArchiveSize>,
    /// Archives the broker could not vouch for when last listed.
    #[serde(default)]
    pub unowned_sizes: BTreeMap<String, UnownedArchiveSize>,
    /// Archives whose size walk ran out of budget, with when: measured
    /// after the others next run, with what budget is left.
    #[serde(default)]
    pub size_deferred_at_ms: BTreeMap<String, i64>,
    /// Archives whose removal proof ran out of budget or failed, with
    /// when: later runs rotate past them and retry each, first and with a
    /// fresh budget, once its retry delay has passed.
    #[serde(default)]
    pub proof_deferred_at_ms: BTreeMap<String, i64>,
    /// The last archive an interrupted listing reached; the next listing
    /// resumes after it. `None` once a listing reaches every archive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listing_cursor: Option<String>,
    /// The pool-side archive directory last seen: while it is absent (an
    /// unmounted volume) and sizes under it are recorded, they are kept and
    /// the total is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool_root: Option<String>,
}

/// `repository`'s [`ArchiveBoundState`] (empty when none was recorded or
/// it cannot be read: the pass then measures from scratch).
pub fn archive_bound_state(host_state: &Path, repository: &str) -> ArchiveBoundState {
    fs::read(recovery_archive_sizes_path(host_state, repository))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Archive staging directories (`.partial`) the bound passes last listed, with
/// the size each was last measured at: being written, or left unfinished. Reads
/// the recorded states only.
pub fn unfinished_archive_staging(host_state: &Path) -> BTreeMap<PathBuf, Option<u64>> {
    recovery_archive_usage(host_state)
        .keys()
        .flat_map(|repository| archive_bound_state(host_state, repository).unowned_sizes)
        .map(|(path, size)| (PathBuf::from(path), size.bytes))
        .filter(|(path, _)| {
            path.file_name()
                .and_then(std::ffi::OsStr::to_str)
                .is_some_and(is_partial_archive_name)
        })
        .collect()
}

/// Record `repository`'s [`ArchiveBoundState`], written atomically.
pub fn record_archive_bound_state(
    host_state: &Path,
    repository: &str,
    state: &ArchiveBoundState,
) -> io::Result<()> {
    let path = recovery_archive_sizes_path(host_state, repository);
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory)?;
    }
    write_atomically(&path, &serde_json::to_vec(state).map_err(io::Error::other)?)
}
