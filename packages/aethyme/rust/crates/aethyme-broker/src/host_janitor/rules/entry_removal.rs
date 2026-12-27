//! Removing a candidate and sweeping what was set aside.

use super::*;

/// What removing one candidate did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Removed {
    pub files: u64,
    pub bytes: u64,
    /// Files or entries kept at removal because they changed, moved or
    /// turned into something else after discovery.
    pub refused: u64,
    /// The deadline stopped the removal (an aside remainder is swept later).
    pub interrupted: bool,
}

/// Remove `candidate`. `recheck` re-judges a whole entry just before it is
/// renamed aside (`Some(reason)` keeps it).
pub fn remove(
    candidate: &Candidate,
    recheck: &dyn Fn(&Candidate) -> Option<String>,
    beat: &mut dyn FnMut(),
    deadline: Instant,
) -> Result<Removed, String> {
    let _span = crate::phase_telemetry::span("host_janitor_remove");
    let mut removed = Removed::default();
    match &candidate.removal {
        Removal::Files(files) => {
            let mut parents = BTreeSet::new();
            for (index, file) in files.iter().enumerate() {
                if index % 256 == 0 {
                    beat();
                    if Instant::now() >= deadline {
                        removed.interrupted = true;
                        break;
                    }
                }
                // Re-read just before unlinking: still a plain, old, regular
                // file reached through plain directories.
                let current = match fs::symlink_metadata(file) {
                    Ok(metadata) => metadata,
                    Err(_) => continue,
                };
                if !current.is_file()
                    || mtime_ms(&current) >= candidate.cutoff_ms
                    || !link_free_below(&candidate.root, file)
                {
                    removed.refused += 1;
                    continue;
                }
                match fs::remove_file(file) {
                    Ok(()) => {
                        removed.files += 1;
                        removed.bytes = removed
                            .bytes
                            .saturating_add(crate::storage_ledger::allocated(&current));
                        if let Some(parent) = file.parent() {
                            parents.insert(parent.to_path_buf());
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => removed.refused += 1,
                }
            }
            // Directories the deletions emptied, deepest first, never the
            // candidate itself or anything above it.
            let mut parents: Vec<PathBuf> = parents.into_iter().collect();
            parents.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
            for parent in parents {
                let mut current = parent;
                while current.starts_with(&candidate.path) && current != candidate.path {
                    if fs::remove_dir(&current).is_err() {
                        break;
                    }
                    match current.parent() {
                        Some(parent) => current = parent.to_path_buf(),
                        None => break,
                    }
                }
            }
        }
        Removal::Entry => {
            if !link_free_below(&candidate.root, &candidate.path) {
                removed.refused += 1;
                crate::phase_telemetry::add("host_janitor_refused_at_removal", Default::default());
                return Ok(removed);
            }
            if let Some(_reason) = recheck(candidate) {
                removed.refused += 1;
                crate::phase_telemetry::add("host_janitor_refused_at_removal", Default::default());
                return Ok(removed);
            }
            let parent = candidate
                .path
                .parent()
                .ok_or_else(|| "a candidate has no parent".to_string())?;
            let aside = parent.join(format!(
                "{ASIDE_PREFIX}{}-{}",
                std::process::id(),
                crate::storage_ledger::now_ms()
            ));
            fs::rename(&candidate.path, &aside)
                .map_err(|error| format!("rename aside {}: {error}", candidate.path.display()))?;
            let (done, bytes) =
                crate::storage_ledger::evict::delete_tree_measured(&aside, beat, Some(deadline))
                    .map_err(|error| format!("delete {}: {error}", aside.display()))?;
            removed.files = candidate.files;
            removed.bytes = bytes;
            removed.interrupted = !done;
        }
    }
    Ok(removed)
}

/// Delete what an interrupted pass left renamed aside in `parent`.
pub fn sweep_aside(parent: &Path, beat: &mut dyn FnMut(), deadline: Instant) {
    for (name, path) in fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| Some((entry.file_name().into_string().ok()?, entry.path())))
    {
        if name.starts_with(ASIDE_PREFIX) {
            crate::warn_unrecorded(
                "remove an interrupted host janitor eviction",
                crate::storage_ledger::evict::delete_tree(&path, beat, Some(deadline)),
            );
        }
    }
}
