//! Listing stashes, from the memo while its key holds.

use super::*;

/// The stash listing of the repository at `main_root`: remembered while the
/// stash set provably did not change, otherwise `list()` (the real `git
/// stash list`), whose answer is then remembered.
pub(in super::super) fn stash_listing(
    main_root: &Path,
    list: impl FnOnce() -> Result<String, String>,
) -> Result<String, String> {
    // A test that runs the proof listings through its own program must see
    // every call: the memo is process-wide, and a hit would skip that program.
    #[cfg(test)]
    if super::super::proof_git_seam_active() {
        return list();
    }
    // Read before the listing: a stash made while Git runs changes the key
    // the next call reads, so it can only cost a re-listing.
    let key = stash_key(main_root);
    if let Some(key) = key.as_ref() {
        let guard = memo()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(entry) = guard.get(main_root)
            && entry.key == *key
            && now().saturating_duration_since(entry.at) < MEMO_MAX_AGE
        {
            crate::phase_telemetry::add("proof_stash_list_memo_hit", Duration::ZERO);
            return Ok(entry.listing.clone());
        }
    }
    crate::phase_telemetry::add("proof_stash_list_memo_miss", Duration::ZERO);
    let listing = {
        let _span = crate::phase_telemetry::span("proof_stash_list");
        list()?
    };
    let mut guard = memo()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    match key {
        Some(key) => {
            if guard.len() >= MEMO_MAX_ENTRIES && !guard.contains_key(main_root) {
                let current = now();
                guard.retain(|_, entry| current.saturating_duration_since(entry.at) < MEMO_MAX_AGE);
                if guard.len() >= MEMO_MAX_ENTRIES {
                    guard.clear();
                }
            }
            guard.insert(
                main_root.to_path_buf(),
                Entry {
                    key,
                    listing: listing.clone(),
                    at: now(),
                },
            );
        }
        None => {
            guard.remove(main_root);
        }
    }
    Ok(listing)
}

/// The change signal of the stash set, `None` when it cannot be proved.
pub(super) fn stash_key(main_root: &Path) -> Option<Vec<FileStamp>> {
    let common = main_root.join(".git");
    if !std::fs::metadata(&common).ok()?.is_dir() {
        return None;
    }
    let files: Vec<PathBuf> = match ref_backend(&common)? {
        RefBackend::Files => vec![
            common.join("logs/refs/stash"),
            common.join("refs/stash"),
            common.join("packed-refs"),
        ],
        RefBackend::Reftable => vec![common.join("reftable/tables.list")],
    };
    let reftable = files.len() == 1;
    let mut key = Vec::with_capacity(files.len());
    for file in files {
        match std::fs::metadata(&file) {
            Ok(metadata) => key.push(Some(stamp(&metadata)?)),
            // Absence is a value for the files backend; the reftable list
            // always exists, so its absence is something unexpected.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && !reftable => {
                key.push(None);
            }
            Err(_) => return None,
        }
    }
    Some(key)
}
