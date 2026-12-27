//! Facts read from the repository's broker configuration.

use super::*;

/// The pull-request size a repository chose in `[review] pr_size` (#239), as
/// `(max_files, max_changed_lines, level)`.
///
/// Stated in guidance only when written: an unconfigured repository keeps its
/// generated files unchanged rather than advertising a default it never chose.
/// `.aethyme/config` in either format (#1223); unreadable reads as absent.
pub(in crate::agents) fn repository_config(repo: &Path) -> Option<toml::Value> {
    aethyme_config::load_config(&repo.join(aethyme_config::CONFIG_DIR), "config")
        .ok()
        .flatten()
        .map(|document| document.value)
}

pub(in crate::agents) fn pr_size_thresholds(repo: &Path) -> Option<(u64, u64, String)> {
    let config = repository_config(repo)?;
    let size = config.get("review")?.get("pr_size")?;
    let files = u64::try_from(size.get("max_files")?.as_integer()?).ok()?;
    let lines = u64::try_from(size.get("max_changed_lines")?.as_integer()?).ok()?;
    let level = match size.get("level") {
        None => "warning",
        Some(value) => value.as_str()?,
    };
    if !matches!(level, "warning" | "error" | "off") {
        return None;
    }
    (files > 0 && lines > 0).then_some((files, lines, level.to_string()))
}

/// Whether `.aethyme/config.toml` sets `[delivery] push_session_branches =
/// true`.
///
/// Anything else -- no file, invalid TOML, a missing key, a non-boolean --
/// reads as false. The policy grants a publication authority, so an
/// unreadable declaration must not grant it; the broker applies the same
/// rule before pushing.
pub(in crate::agents) fn pushes_session_branches(repo: &Path) -> bool {
    repository_config(repo)
        .and_then(|config| {
            config
                .get("delivery")?
                .get("push_session_branches")?
                .as_bool()
        })
        .unwrap_or(false)
}
