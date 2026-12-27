//! Reading the committed configuration from the fetched default branch.

use super::*;

pub(super) fn committed_config_from_default(
    repo: &GitRepo,
    observation: &Result<Option<(String, String)>, crate::GitError>,
) -> Result<Option<String>, aethyme_config::ConfigSourceError> {
    let main_root = repo.root();
    let Some((_, commit)) =
        observation
            .as_ref()
            .map_err(|error| aethyme_config::ConfigSourceError::Read {
                path: main_root.join(aethyme_config::CONFIG_DIR).join("config"),
                message: format!("could not resolve the fetched default branch: {error}"),
            })?
    else {
        return Ok(None);
    };
    match repo.config_at_resolved_commit_checked(commit, "config") {
        Ok(Some(text)) => Ok(Some(text.toml_text()?.into_owned())),
        Ok(None) => Ok(None),
        Err(crate::GitError::Config(error)) => Err(*error),
        Err(error) => Err(aethyme_config::ConfigSourceError::Read {
            path: main_root.join(aethyme_config::CONFIG_DIR).join("config"),
            message: format!(
                "could not read configuration from the fetched default branch: {error}"
            ),
        }),
    }
}
