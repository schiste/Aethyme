//! Overlays and the view of a snapshot.

use super::*;

/// Incremental overlays were measured and dropped (X2): always refused.
pub fn build_overlay(
    _store: &CollaborationStore,
    _base: &str,
    _snapshot: &SourceSnapshotId,
    _options: &ViewOptions,
) -> Result<String, ViewError> {
    Err(ViewError::OverlaysUnsupported)
}

/// The published view of `snapshot` under `options`' profile, building it
/// first when there is none.
pub fn view_for_snapshot(
    store: &CollaborationStore,
    snapshot: &SourceSnapshotId,
    options: &ViewOptions,
) -> Result<ViewReader, ViewError> {
    let name = view_name(snapshot, &options.profile);
    match open_view_for(store, &name, &options.profile) {
        Err(ViewError::NotFound { .. } | ViewError::Retired { .. }) => {
            build_view(store, snapshot, options)?;
            open_view_for(store, &name, &options.profile)
        }
        other => other,
    }
}
