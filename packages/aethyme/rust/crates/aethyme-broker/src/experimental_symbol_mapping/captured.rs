//! Capturing the snapshots a binding is made from.

use super::*;

impl<'a> CapturedCloneSnapshot<'a> {
    pub(super) fn new(
        clone_id: RecordId,
        repo_component: impl Into<String>,
        source: &'a SourceSnapshot,
    ) -> Self {
        Self {
            clone_id,
            repo_component: repo_component.into(),
            source,
        }
    }
}

impl CloneSnapshotBinding {
    #[cfg(test)]
    pub(super) fn from_snapshots_for_test(
        association_record_id: RecordId,
        left_project_id: ProjectId,
        right_project_id: ProjectId,
        left: CapturedCloneSnapshot<'_>,
        right: CapturedCloneSnapshot<'_>,
        profile: RecordId,
    ) -> Result<Self, BindingError> {
        let CapturedCloneSnapshot {
            clone_id: left_clone_id,
            repo_component: left_repo_component,
            source: left_source,
        } = left;
        let CapturedCloneSnapshot {
            clone_id: right_clone_id,
            repo_component: right_repo_component,
            source: right_source,
        } = right;
        if left_clone_id == right_clone_id {
            return Err(BindingError::SameClone);
        }
        if left_project_id == right_project_id {
            return Err(BindingError::SameProject);
        }
        if left_repo_component.is_empty()
            || right_repo_component.is_empty()
            || left_repo_component.contains(':')
            || right_repo_component.contains(':')
        {
            return Err(BindingError::InvalidRepoComponent);
        }
        Ok(Self {
            association_record_id,
            left_project_id,
            right_project_id,
            left_clone_id,
            right_clone_id,
            left_source_snapshot: left_source.id(),
            right_source_snapshot: right_source.id(),
            profile,
            left_repo_component,
            right_repo_component,
        })
    }
}
