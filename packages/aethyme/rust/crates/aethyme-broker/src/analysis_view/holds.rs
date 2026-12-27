//! Holding a view.

use super::*;

pub(super) fn ensure_existing_hold_belongs_to(path: &Path, holder: &str) -> Result<(), ViewError> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(ViewError::Io {
            path: path.to_path_buf(),
            source,
        }),
        Ok(metadata) if !metadata.file_type().is_file() => Err(ViewError::Corrupt {
            view: path.display().to_string(),
            detail: "hold path is not a regular file".into(),
        }),
        Ok(_) => {
            let bytes = std::fs::read(path).map_err(io(path))?;
            let existing: ViewHold =
                serde_json::from_slice(&bytes).map_err(|error| ViewError::Corrupt {
                    view: path.display().to_string(),
                    detail: error.to_string(),
                })?;
            let expected = hold_filename(&existing.holder);
            if existing.holder == holder
                && path.file_name().and_then(|name| name.to_str()) == Some(expected.as_str())
            {
                Ok(())
            } else {
                Err(ViewError::Corrupt {
                    view: path.display().to_string(),
                    detail: "hold identity does not match its path".into(),
                })
            }
        }
    }
}

/// Record that `holder` (an X3 report, an L3 context) relies on `view` until
/// `until_ms`, or until released. A held view is neither retired nor
/// reclaimed. The lock order is the archive's shared lock, then the view
/// lifecycle lock, matching readers and retirement.
pub fn hold_view(
    store: &CollaborationStore,
    view: &str,
    holder: &str,
    until_ms: Option<i64>,
) -> Result<(), ViewError> {
    if holder.is_empty() || holder.len() > 200 {
        return Err(ViewError::InvalidHolder);
    }
    let _archive = archive_use(store)?;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let view_dir = views_root(store).join(view);
    if current_generation(&view_dir)?.is_none() || is_retired(&view_dir)? {
        return Err(ViewError::NotFound { view: view.into() });
    }
    let _lifecycle = lock_lifecycle(&view_dir)?;
    if current_generation(&view_dir)?.is_none() || is_retired(&view_dir)? {
        return Err(ViewError::NotFound { view: view.into() });
    }
    let dir = ensure_holds_dir(&view_dir)?;
    let path = dir.join(hold_filename(holder));
    ensure_existing_hold_belongs_to(&path, holder)?;
    let body = serde_json::to_vec(&ViewHold {
        holder: holder.into(),
        until_ms,
    })
    .expect("a hold serializes");
    write_hold_atomic(&dir, &path, &body)
}
