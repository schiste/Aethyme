//! The materialization and its plan.

use super::*;

pub(super) fn materialize_in_inner(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    snapshot: &ExecutionSnapshot,
    temporary_root: Option<&Path>,
    before_reconstruct: &mut dyn FnMut(&str, &Path),
    on_reconstruct_error: &mut dyn FnMut(&archive::ArchiveError),
) -> Result<MaterializedInputs, SnapshotError> {
    let _authority = target::authorize(store, owner)?;
    current(store, owner, snapshot.target_revision())?;
    // Never trust a caller-edited descriptor or a stale retained ref.
    let retained = load(store, snapshot.reference())?;
    if retained != *snapshot {
        return Err(SnapshotError::Tampered);
    }
    let _archive = crate::collaboration_gc::archive_use(store)?;
    let spec = snapshot.spec();
    // Validate all roles and their combined output before creating even the
    // temporary workspace. No partial role tree is written for an oversized
    // descriptor.
    with_materialization_plan(
        || inspect_roles(store, spec, MAX_INPUT_BYTES),
        |plan| {
            let mut builder = tempfile::Builder::new();
            builder.prefix("aethyme-execution-");
            let workspace = if let Some(root) = temporary_root {
                builder.tempdir_in(root)?
            } else {
                builder.tempdir()?
            };
            for role in plan.roles {
                let path = workspace.path().join(role.name);
                before_reconstruct(role.name, &path);
                if let Err(error) =
                    archive::reconstruct_bounded(store, &role.id, &path, RECONSTRUCTION_LIMITS)
                {
                    on_reconstruct_error(&error);
                    return Err(error.into());
                }
                verify_materialized(&path, &role.manifest)?;
            }
            Ok(MaterializedInputs {
                workspace,
                snapshot: snapshot.clone(),
            })
        },
    )
}

/// Keep workspace creation behind complete validation of all materialized
/// roles. This small seam makes the no-write-on-refusal ordering testable.
pub(super) fn with_materialization_plan<T>(
    inspect: impl FnOnce() -> Result<MaterializationPlan, SnapshotError>,
    materialize: impl FnOnce(MaterializationPlan) -> Result<T, SnapshotError>,
) -> Result<T, SnapshotError> {
    materialize(inspect()?)
}

pub(super) struct MaterializationRole {
    pub(super) name: &'static str,
    pub(super) id: SourceSnapshotId,
    pub(super) manifest: SourceSnapshot,
}

/// Every role is validated before the destination workspace is created. This
/// plan is the complete set of files and directories that the broker writer
/// may materialize for this execution.
pub(super) struct MaterializationPlan {
    pub(super) roles: Vec<MaterializationRole>,
}
