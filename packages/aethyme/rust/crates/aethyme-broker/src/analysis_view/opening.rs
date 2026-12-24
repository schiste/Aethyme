//! Opening a view.

use super::*;

/// Pin `view`'s published generation for reading.
pub fn open_view(store: &CollaborationStore, view: &str) -> Result<ViewReader, ViewError> {
    let view_dir = views_root(store).join(view);
    // Archive first, then lifecycle, so reclamation and retirement cannot
    // cross a reader's retired check and generation pin.
    let _archive = archive_use(store)?;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    if is_retired(&view_dir)? {
        return Err(ViewError::Retired { view: view.into() });
    }
    if current_generation(&view_dir)?.is_none() {
        return Err(ViewError::NotFound { view: view.into() });
    }
    let _lifecycle = lock_lifecycle_shared(&view_dir)?;
    if is_retired(&view_dir)? {
        return Err(ViewError::Retired { view: view.into() });
    }
    // CURRENT may move between reading the pointer and pinning; pin, then
    // confirm the generation still exists.
    for _ in 0..3 {
        let Some(generation) = current_generation(&view_dir)? else {
            return Err(ViewError::NotFound { view: view.into() });
        };
        let dir = view_dir.join(format!("gen-{generation}"));
        let pin_path = dir.join(".pin");
        // Opened, never created: a sealed generation is not modified.
        let Ok(pin) = File::open(&pin_path) else {
            continue;
        };
        pin.lock_shared().map_err(io(&pin_path))?;
        if !dir.join("manifest.json").is_file() {
            continue;
        }
        let manifest = read_manifest(&dir)?;
        return Ok(ViewReader {
            dir,
            project_dir: store.project_dir().to_path_buf(),
            manifest,
            _pin: pin,
        });
    }
    Err(ViewError::NotFound { view: view.into() })
}

/// [`open_view`], refusing a view built under another profile (T90).
pub fn open_view_for(
    store: &CollaborationStore,
    view: &str,
    profile: &ViewProfile,
) -> Result<ViewReader, ViewError> {
    let reader = open_view(store, view)?;
    if reader.manifest.profile != *profile {
        return Err(ViewError::IncompatibleProfile {
            view: view.into(),
            expected: profile.digest(),
            found: reader.manifest.profile_digest.clone(),
        });
    }
    Ok(reader)
}
