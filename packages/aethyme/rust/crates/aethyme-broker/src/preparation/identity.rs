//! Repository identity and grant release.

use super::*;

pub(super) fn repository_identity(broker: &Broker) -> String {
    repository_identity_for_repo(broker.repo_handle())
}

pub(crate) fn repository_identity_for_repo(repo: &crate::GitRepo) -> String {
    crate::resolve_remote_target(repo, "origin", None)
        .map(|target| hash_text(&target.coordination_key))
        .unwrap_or_else(|_| hash_text(&repo.root().to_string_lossy()))
}

pub(super) fn release_grant(
    coordinator: &mut Option<HostResourceCoordinator>,
    grant: &mut Option<crate::HostResourceGrant>,
) -> Result<(), PreparationError> {
    match (coordinator.as_mut(), grant.as_ref()) {
        (Some(coordinator), Some(leased_grant)) => {
            coordinator.release_waiting(leased_grant, PREPARATION_RELEASE_WAIT)?;
            grant.take();
        }
        (Some(_), None) | (None, None) => {}
        (None, Some(_)) => {
            return Err(PreparationError::InvalidState {
                path: "host-resource lease".into(),
                reason: "coordinator and acquired grant are inconsistent".into(),
            });
        }
    }
    Ok(())
}
