//! Removing a view that nobody holds.

use super::*;

pub(super) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

/// Retire `view`: no new reader may open it, and reclamation
/// (`collaboration_gc`, the `view` class) then removes its generations.
/// Refused while a consumer holds it or a reader pins it (T86).
///
/// A pin can outlive its reader by an instant when another thread of the
/// reading process forks a child, which shares the lock until it execs; a
/// `pinned` refusal right after a release is safe to retry.
pub fn retire(store: &CollaborationStore, view: &str) -> Result<(), ViewError> {
    let _archive = archive_use(store)?;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let view_dir = views_root(store).join(view);
    if current_generation(&view_dir)?.is_none() {
        return Err(ViewError::NotFound { view: view.into() });
    }
    let _lifecycle = lock_lifecycle(&view_dir)?;
    let Some(generation) = current_generation(&view_dir)? else {
        return Err(ViewError::NotFound { view: view.into() });
    };
    let holders = live_holds(&view_dir, now_ms())?;
    if holders.count > 0 {
        return Err(ViewError::Held {
            view: view.into(),
            holders: holders.count,
        });
    }
    let pin = view_dir.join(format!("gen-{generation}/.pin"));
    let Some(_held) = try_exclusive(&pin)? else {
        return Err(ViewError::Pinned {
            view: view.into(),
            generation,
        });
    };
    write_synced(&view_dir.join("RETIRED"), b"retired\n")?;
    sync_dir(&view_dir)
}
