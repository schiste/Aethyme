//! Moving items to the trash and finishing a generation.

use super::*;

pub(super) fn trash_dir(store: &CollaborationStore, generation: i64) -> PathBuf {
    store.project_dir().join(format!("spool/gc/{generation}"))
}

pub(super) fn trash_path(store: &CollaborationStore, generation: i64, relpath: &str) -> PathBuf {
    trash_dir(store, generation).join(relpath.replace('/', "%"))
}

/// Move `relpath` into the generation's trash. Already moved is success.
pub(super) fn move_to_trash(
    store: &CollaborationStore,
    generation: i64,
    relpath: &str,
    touched: &mut BTreeSet<PathBuf>,
) -> Result<(), GcError> {
    let source = store.project_dir().join(relpath);
    let target = trash_path(store, generation, relpath);
    match std::fs::rename(&source, &target) {
        Ok(()) => {
            if let Some(parent) = source.parent() {
                touched.insert(parent.to_path_buf());
            }
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source_error) => Err(io(&source, source_error)),
    }
}

pub(super) fn finish_generation(
    store: &mut CollaborationStore,
    generation: i64,
) -> Result<(), GcError> {
    store.connection().execute(
        "UPDATE gc_generations SET state = 'trashed' WHERE generation = ?1",
        [generation],
    )?;
    let dir = trash_dir(store, generation);
    match std::fs::remove_dir_all(&dir) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(source) => return Err(io(&dir, source)),
    }
    if let Some(parent) = dir.parent() {
        sync_directory(parent)?;
    }
    store.connection().execute(
        "UPDATE gc_generations SET state = 'done', finished_ms = ?2 WHERE generation = ?1",
        rusqlite::params![generation, now_ms()],
    )?;
    Ok(())
}
