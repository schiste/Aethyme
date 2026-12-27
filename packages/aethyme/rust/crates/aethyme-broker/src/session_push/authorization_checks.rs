//! Whether the repository's policy authorizes a session push.

use super::*;

pub(crate) fn push_authorized(
    repo: &GitRepo,
    default: &TrackedDefault,
) -> Result<bool, BrokerOpError> {
    push_authorized_by(policy_text(repo, default)?.as_deref())
}

pub(crate) fn policy_text(
    repo: &GitRepo,
    default: &TrackedDefault,
) -> Result<Option<String>, BrokerOpError> {
    repo.config_at_resolved_commit_checked(&default.commit, "config")?
        .map(|text| text.toml_text().map(|text| text.into_owned()))
        .transpose()
        .map_err(|error| crate::GitError::from(error).into())
}

pub(crate) fn push_authorized_by(text: Option<&str>) -> Result<bool, BrokerOpError> {
    let Some(text) = text else {
        return Ok(false);
    };
    let config = RepositoryDeliveryConfig::from_config_text(text).map_err(refused)?;
    Ok(config.is_some_and(|config| config.push_session_branches))
}
