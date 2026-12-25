//! Removing a retired package store or cache tree.

use super::*;

/// Entries a sweep's bounded package-store measurement may visit.
pub(super) const PACKAGE_STORE_MEASUREMENT_MAX_ENTRIES: usize = 200_000;

/// Remove a retired package store within `deadline`, counting it as one
/// removed entry when complete. Returns whether it is gone.
pub(super) fn remove_retired_package_store(
    path: &Path,
    deadline: std::time::Instant,
    root_binding: Option<&crate::broker::PreparationCacheRootBinding>,
    removed: &mut usize,
    filesystem_entries_reclaimed: &mut usize,
) -> bool {
    let started = Instant::now();
    let result = remove_preparation_cache_tree_with_binding_and_observer(
        path,
        Some(deadline),
        root_binding,
        &mut || Ok(()),
    );
    crate::phase_telemetry::add("package_store_retired_removal", started.elapsed());
    match result {
        Ok((TreeRemoval::Complete, count)) => {
            *removed = removed.saturating_add(1);
            *filesystem_entries_reclaimed = filesystem_entries_reclaimed.saturating_add(count);
            true
        }
        Ok((TreeRemoval::Interrupted, count)) => {
            *filesystem_entries_reclaimed = filesystem_entries_reclaimed.saturating_add(count);
            false
        }
        Err(error) => {
            *filesystem_entries_reclaimed =
                filesystem_entries_reclaimed.saturating_add(error.entries_reclaimed);
            false
        }
    }
}

/// Remove a preparation-cache tree while revalidating its captured root
/// before every unlink and any witness restoration.
pub(super) fn remove_preparation_cache_tree_with_binding_and_observer(
    path: &Path,
    deadline: Option<std::time::Instant>,
    root_binding: Option<&crate::broker::PreparationCacheRootBinding>,
    observer: &mut impl FnMut() -> std::io::Result<()>,
) -> Result<(TreeRemoval, usize), crate::gc::TreeRemovalError> {
    let validate_binding = || {
        if let Some(binding) = root_binding {
            binding.validate().map_err(|error| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("captured preparation-cache root changed: {error}"),
                )
            })?;
        }
        Ok(())
    };
    validate_binding().map_err(|source| crate::gc::TreeRemovalError {
        source,
        entries_reclaimed: 0,
    })?;
    let result = remove_condemned_tree_with_progress_and_guard(path, None, deadline, || {
        observer()?;
        validate_binding()
    });
    match result {
        Ok((outcome, entries_reclaimed)) => {
            validate_binding().map_err(|source| crate::gc::TreeRemovalError {
                source,
                entries_reclaimed,
            })?;
            Ok((outcome, entries_reclaimed))
        }
        Err(error) => Err(error),
    }
}
