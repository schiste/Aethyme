//! Materializing a snapshot's inputs.

use super::*;

pub fn materialize(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    snapshot: &ExecutionSnapshot,
) -> Result<MaterializedInputs, SnapshotError> {
    materialize_in(store, owner, snapshot, None)
}

pub(crate) fn materialize_in(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    snapshot: &ExecutionSnapshot,
    temporary_root: Option<&Path>,
) -> Result<MaterializedInputs, SnapshotError> {
    let mut before_reconstruct = |_: &str, _: &Path| {};
    let mut on_reconstruct_error = |_: &archive::ArchiveError| {};
    materialize_in_inner(
        store,
        owner,
        snapshot,
        temporary_root,
        &mut before_reconstruct,
        &mut on_reconstruct_error,
    )
}

#[cfg(all(test, target_os = "macos"))]
pub(crate) fn materialize_in_observed(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    snapshot: &ExecutionSnapshot,
    temporary_root: Option<&Path>,
    before_reconstruct: &mut dyn FnMut(&str, &Path),
    on_reconstruct_error: &mut dyn FnMut(&archive::ArchiveError),
) -> Result<MaterializedInputs, SnapshotError> {
    materialize_in_inner(
        store,
        owner,
        snapshot,
        temporary_root,
        before_reconstruct,
        on_reconstruct_error,
    )
}
