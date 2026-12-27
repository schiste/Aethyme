//! The configuration committed on the default branch.

use super::*;

pub(crate) fn repository_config_from_default_observation(
    repo: &GitRepo,
    observation: &Result<Option<(String, String)>, crate::GitError>,
) -> Result<Option<(String, &'static str)>, aethyme_config::ConfigSourceError> {
    repository_config_with_fallback(
        repo.root(),
        committed_config_from_default(repo, observation)?,
    )
}

/// `.aethyme/config` as committed on the fetched default branch, if there
/// is one and it holds the file, as TOML text.
pub(crate) fn committed_repository_config_checked(
    main_root: &Path,
) -> Result<Option<String>, aethyme_config::ConfigSourceError> {
    let Some(text) = committed_config_text(main_root)? else {
        return Ok(None);
    };
    if let Err(error) = text.parse::<toml::Value>() {
        return Err(aethyme_config::ConfigSourceError::Invalid {
            path: main_root
                .join(aethyme_config::CONFIG_DIR)
                .join("config.toml"),
            location: None,
            key_path: None,
            code: "config_invalid_toml",
            message: format!("the committed configuration is not valid TOML: {error}"),
        });
    }
    Ok(Some(text))
}

pub(super) fn committed_config_text(
    main_root: &Path,
) -> Result<Option<String>, aethyme_config::ConfigSourceError> {
    crate::status_reads::committed_configuration(main_root, || {
        committed_config_text_uncached(main_root)
    })
}

fn committed_config_text_uncached(
    main_root: &Path,
) -> Result<Option<String>, aethyme_config::ConfigSourceError> {
    // The caller already supplies the main checkout root. Reuse that path
    // without another discovery process; ref and content reads remain fresh
    // for each command-local observation.
    let repo = GitRepo::at_known_root(main_root);
    committed_config_from_default(&repo, &repo.upstream_default_checked())
}
