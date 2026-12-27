//! Releasing and listing holds.

use super::*;

/// Release `holder`'s hold on `view`. `false` when there was none.
pub fn release_view_hold(
    store: &mut CollaborationStore,
    view: &str,
    holder: &str,
) -> Result<bool, ViewError> {
    let _archive = archive_use(store)?;
    let _response = crate::collaboration_sensitive::response_use_for_view_hold_release(store)?;
    let view_dir = views_root(store).join(view);
    if std::fs::symlink_metadata(&view_dir)
        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    {
        return Ok(false);
    }
    let _lifecycle = lock_lifecycle(&view_dir)?;
    let dir = holds_dir(&view_dir);
    match std::fs::symlink_metadata(&dir) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(source) => return Err(ViewError::Io { path: dir, source }),
        Ok(metadata) if !metadata.file_type().is_dir() => {
            return Err(ViewError::Corrupt {
                view: view_dir.display().to_string(),
                detail: "holds path is not a real directory".into(),
            });
        }
        Ok(_) => {}
    };
    let path = dir.join(hold_filename(holder));
    ensure_existing_hold_belongs_to(&path, holder)?;
    match std::fs::remove_file(&path) {
        Ok(()) => {
            sync_dir(&dir)?;
            crate::collaboration_sensitive::record_released_view_hold(store, &path)?;
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(io(&path)(error)),
    }
}

/// The holds on `view_dir` that are still live at `now_ms`. Malformed or
/// unreadable entries are reported as unknown and count as live.
pub(crate) fn live_holds(view_dir: &Path, now_ms: i64) -> Result<LiveHolds, ViewError> {
    let dir = holds_dir(view_dir);
    match std::fs::symlink_metadata(&dir) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(LiveHolds::default());
        }
        Err(source) => return Err(ViewError::Io { path: dir, source }),
        Ok(metadata) if !metadata.file_type().is_dir() => {
            return Err(ViewError::Corrupt {
                view: view_dir.display().to_string(),
                detail: "holds path is not a real directory".into(),
            });
        }
        Ok(_) => {}
    }
    let entries = std::fs::read_dir(&dir).map_err(io(&dir))?;
    let mut scan = LiveHolds::default();
    for entry in entries {
        let entry = entry.map_err(io(&dir))?;
        let filename = entry.file_name().to_string_lossy().into_owned();
        if is_hold_temporary(&filename) && entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        if !filename.ends_with(".json") {
            scan.count += 1;
            scan.unknown.push(filename);
            continue;
        }
        let path = entry.path();
        let parsed = entry
            .file_type()
            .ok()
            .filter(|kind| kind.is_file())
            .and_then(|_| std::fs::read(&path).ok())
            .and_then(|bytes| serde_json::from_slice::<ViewHold>(&bytes).ok());
        match parsed {
            Some(hold) if filename == hold_filename(&hold.holder) => {
                if hold.until_ms.is_none_or(|until| until > now_ms) {
                    scan.count += 1;
                }
            }
            Some(_) | None => {
                scan.count += 1;
                scan.unknown.push(filename);
            }
        }
    }
    Ok(scan)
}
