//! The repository configuration text and where it came from.

use super::*;

/// The repository's `.aethyme/config` (TOML or YAML, #1223) under the
/// broker's one trust rule: as committed on the fetched default branch when
/// that exists, else the main checkout's working-tree file. `[promote]` and
/// `[worktrees]` both read it. The text is TOML: a YAML file is validated and
/// rendered from the same value. An ambiguous or invalid file reads as absent
/// here; callers that must report it use [`repository_config_checked`].
pub(crate) fn repository_config_text(main_root: &Path) -> Option<String> {
    repository_config_with_source(main_root).map(|(text, _)| text)
}

/// [`repository_config_text`] and where it came from: `committed` (the
/// fetched default branch) or `working_copy` (the main checkout's file, used
/// when there is no fetched default branch or it does not hold the file).
pub(crate) fn repository_config_with_source(main_root: &Path) -> Option<(String, &'static str)> {
    repository_config_checked(main_root).ok().flatten()
}

/// [`repository_config_with_source`], keeping why the configuration could
/// not be resolved: two format twins, or YAML outside the strict subset.
pub(crate) fn repository_config_checked(
    main_root: &Path,
) -> Result<Option<(String, &'static str)>, aethyme_config::ConfigSourceError> {
    crate::status_reads::configuration(main_root, || {
        repository_config_with_fallback(main_root, committed_config_text(main_root)?)
    })
}

pub(super) fn repository_config_with_fallback(
    main_root: &Path,
    committed: Option<String>,
) -> Result<Option<(String, &'static str)>, aethyme_config::ConfigSourceError> {
    if let Some(text) = committed {
        return Ok(Some((text, "committed")));
    }
    aethyme_config::read_config_text(&main_root.join(aethyme_config::CONFIG_DIR), "config")?
        .map(|text| {
            text.toml_text()
                .map(|toml| (toml.into_owned(), "working_copy"))
        })
        .transpose()
}
