//! Preparing a managed gate cache.

use super::*;

pub(super) fn prepare_managed_gate_cache(
    policy: Option<&ManagedGateCache>,
    repository: &str,
    checkout: &GitRepo,
    progress: &dyn GateProgressSink,
    gate_name: &str,
    storage: GateStorageLocations,
) -> Result<Option<ManagedGateCacheRuntime>, std::io::Error> {
    if policy.is_none() {
        return Ok(None);
    }
    let root = storage.gate_cache_dir().ok_or_else(|| {
        std::io::Error::other("cannot find per-user cache directory; set AETHYME_HOST_CACHE_DIR")
    })?;
    // Pruned units are staged beside the cache, under `root` (the host
    // cache, or the storage root `[placement]` names: the same volume as
    // the units), and handed to the storage worker, which removes every
    // root's `.aethyme-storage-evicting-*` leftovers in the background on
    // every pass; with the worker off, they go inline.
    let deferred_to = storage
        .resource_db_path()
        .ok()
        .and_then(|registry| registry.parent().map(Path::to_path_buf))
        .filter(|host_state| crate::storage_ledger::check::enabled(host_state));
    let mut runtime = prepare_managed_gate_cache_in(
        policy,
        repository,
        progress,
        gate_name,
        &root,
        deferred_to.as_deref(),
    )?;
    if let Some(runtime) = runtime.as_mut() {
        let files = checkout
            .working_state_files()
            .map_err(|error| std::io::Error::other(format!("list the tree's sources: {error}")))?;
        runtime.provenance.sources_refreshed =
            refresh_source_mtimes(checkout.root(), &files, SystemTime::now())?;
    }
    Ok(runtime)
}

/// Issue #391: the managed cache is one `CARGO_TARGET_DIR` shared by every
/// worktree of the repository. Cargo decides whether a workspace member is
/// fresh by comparing the mtimes of the sources its dep-info lists, resolved
/// against the *current* package root, with the artifact's own mtime; the
/// member's package id and metadata hash do not depend on which worktree it
/// lives in. So once worktree A has built into the cache, worktree B's
/// different but older sources look up to date and B's gate executes A's
/// code, then records that verdict against B's tree. Reproduced with two
/// worktrees of a two-crate workspace: the second build ran the first
/// tree's library in either order.
///
/// Advancing every file of the tree under test to `now` before the command
/// runs makes each of them newer than any artifact already in the cache, so
/// every workspace member (and every build script that watches a tree file)
/// is rebuilt from this tree. Registry and git dependencies are fingerprinted
/// by version and source id, not by mtime, so the expensive third-party
/// artifacts are still reused. Only mtimes change: file content, and with it
/// the tree hash the verdict is keyed on, stays identical.
///
/// Symlinks are skipped rather than followed, so the refresh never reaches
/// outside the checkout; a symlinked source is still read through its
/// target, which the tree does not own. A tracked path deleted in the
/// worktree is skipped. Any other failure is an error: a gate that cannot
/// prove it will rebuild from its own tree must not run.
pub(super) fn refresh_source_mtimes(
    root: &Path,
    files: &[String],
    now: SystemTime,
) -> Result<u64, std::io::Error> {
    let mut refreshed = 0_u64;
    for relative in files {
        let path = root.join(relative);
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(with_path(error, "inspect", &path)),
        };
        if !metadata.file_type().is_file() {
            continue;
        }
        // futimens needs ownership, not write access, so a read-only
        // handle also refreshes read-only files.
        std::fs::File::open(&path)
            .and_then(|file| file.set_modified(now))
            .map_err(|error| with_path(error, "refresh the mtime of", &path))?;
        refreshed += 1;
    }
    Ok(refreshed)
}

fn with_path(error: std::io::Error, action: &str, path: &Path) -> std::io::Error {
    std::io::Error::new(
        error.kind(),
        format!("{action} {}: {error}", path.display()),
    )
}
