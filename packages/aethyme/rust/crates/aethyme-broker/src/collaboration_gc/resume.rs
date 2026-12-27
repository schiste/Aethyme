//! Resuming an interrupted collection.

use super::*;

/// Unlink an ended operation's lock file while holding its flock. `None`
/// when it was removed; otherwise why it stays.
pub(super) fn unlink_operation_lock(
    store: &CollaborationStore,
    item: &GcItem,
) -> Result<Option<&'static str>, GcError> {
    let path = store.project_dir().join(&item.relpath);
    if !std::fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_file()) {
        return Ok(Some("no_longer_eligible"));
    }
    // Never created here: a missing file is not recreated.
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Some("no_longer_eligible"));
        }
        Err(source) => return Err(io(&path, source)),
    };
    match file.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => return Ok(Some("lock_held")),
        Err(std::fs::TryLockError::Error(source)) => return Err(io(&path, source)),
    }
    let operation = item
        .relpath
        .trim_start_matches("spool/capture/")
        .trim_end_matches(".lock");
    let state: Option<String> = store
        .read_connection()
        .query_row(
            "SELECT state FROM capture_operations WHERE operation_id = ?1",
            [operation],
            |row| row.get(0),
        )
        .optional()?;
    if !matches!(
        state.as_deref(),
        Some("committed" | "acknowledged" | "refused" | "aborted")
    ) {
        return Ok(Some("retryable_operation"));
    }
    std::fs::remove_file(&path).map_err(|source| io(&path, source))?;
    if let Some(parent) = path.parent() {
        sync_directory(parent)?;
    }
    drop(file);
    Ok(None)
}

/// The generation's trash directory, created under real directories only.
pub(super) fn prepare_trash(
    store: &CollaborationStore,
    generation: i64,
) -> Result<PathBuf, GcError> {
    let mut unknown = Vec::new();
    for relative in ["spool", "spool/gc"] {
        if !real_dir(store, relative, &mut unknown)? && !unknown.is_empty() {
            return Err(GcError::SymlinkedPath {
                path: store.project_dir().join(relative),
            });
        }
    }
    let trash = trash_dir(store, generation);
    std::fs::create_dir_all(&trash).map_err(|source| io(&trash, source))?;
    if !real_dir(store, &format!("spool/gc/{generation}"), &mut unknown)? {
        return Err(GcError::SymlinkedPath { path: trash });
    }
    Ok(trash)
}

/// Finish every interrupted generation. Each file is revalidated first: one
/// that something now relies on is put back, the rest are removed.
pub fn resume(
    store: &mut CollaborationStore,
    options: &GcOptions,
) -> Result<Vec<Resumed>, GcError> {
    let _authority = crate::local_authority::archive_guard(store)?;
    options.validate()?;
    let Some(_exclusive) = try_exclusive(store)? else {
        return Err(GcError::ArchiveInUse);
    };
    let pending: Vec<(i64, String)> = store
        .read_connection()
        .prepare(
            "SELECT generation, state FROM gc_generations WHERE state != 'done'
             ORDER BY generation",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let mut resumed = Vec::new();
    for (generation, state) in pending {
        let (mut removed, mut restored) = (0, 0);
        if state == "trashing" {
            // Judge every file as if it were still in place: put moved files
            // back first, then survey.
            let rows: Vec<String> = store
                .read_connection()
                .prepare("SELECT relpath FROM gc_trash WHERE generation = ?1")?
                .query_map([generation], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
            let mut moved_back = BTreeSet::new();
            for relpath in &rows {
                let trashed = trash_path(store, generation, relpath);
                let original = store.project_dir().join(relpath);
                let present = |path: &Path| std::fs::symlink_metadata(path).is_ok();
                if !present(&trashed) {
                    continue;
                }
                if !present(&original) {
                    std::fs::rename(&trashed, &original).map_err(|source| io(&original, source))?;
                    moved_back.insert(relpath.clone());
                    continue;
                }
                // A later build reused the generation's name: the trashed copy
                // is the older one, and views are rebuildable.
                if std::fs::symlink_metadata(&trashed).is_ok_and(|metadata| metadata.is_dir()) {
                    std::fs::remove_dir_all(&trashed).map_err(|source| io(&trashed, source))?;
                    continue;
                }
                // A later capture wrote it again. Keep whichever copy matches
                // its name; a copy that does not is set aside, never deleted.
                let Some(digest) = object_digest(relpath) else {
                    std::fs::remove_file(&trashed).map_err(|source| io(&trashed, source))?;
                    continue;
                };
                let aside = |suffix: &str| {
                    let mut name = original.file_name().unwrap_or_default().to_os_string();
                    name.push(format!(".corrupt-{generation}-{suffix}"));
                    original.with_file_name(name)
                };
                if intact_at(&original, &digest) {
                    if intact_at(&trashed, &digest) {
                        std::fs::remove_file(&trashed).map_err(|source| io(&trashed, source))?;
                    } else {
                        let aside = aside("trashed");
                        std::fs::rename(&trashed, &aside).map_err(|source| io(&aside, source))?;
                    }
                } else if intact_at(&trashed, &digest) {
                    let set_aside = aside("original");
                    std::fs::rename(&original, &set_aside)
                        .map_err(|source| io(&set_aside, source))?;
                    std::fs::rename(&trashed, &original).map_err(|source| io(&original, source))?;
                    moved_back.insert(relpath.clone());
                } else {
                    let aside = aside("trashed");
                    std::fs::rename(&trashed, &aside).map_err(|source| io(&aside, source))?;
                }
                if let Some(parent) = original.parent() {
                    sync_directory(parent)?;
                }
            }
            let survey = survey(store, options, Some(generation), &BTreeSet::new())?;
            if !survey.blockers.is_empty() {
                return Err(GcError::Blocked(survey.blockers));
            }
            let trash = prepare_trash(store, generation)?;
            let mut touched = BTreeSet::new();
            for relpath in &rows {
                // The same integrity check apply makes: a file that does not
                // hash to its name is not reclamation's to remove.
                let intact_object = object_digest(relpath)
                    .is_none_or(|digest| intact_at(&store.project_dir().join(relpath), &digest));
                if survey.candidates.contains_key(relpath) && intact_object {
                    move_to_trash(store, generation, relpath, &mut touched)?;
                    removed += 1;
                } else if moved_back.contains(relpath) || store.project_dir().join(relpath).exists()
                {
                    restored += 1;
                }
            }
            for dir in touched.iter().chain(std::iter::once(&trash)) {
                sync_directory(dir)?;
            }
        }
        finish_generation(store, generation)?;
        resumed.push(Resumed {
            generation,
            removed,
            restored,
        });
    }
    Ok(resumed)
}
