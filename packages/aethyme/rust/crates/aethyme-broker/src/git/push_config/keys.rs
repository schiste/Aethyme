//! Which configuration keys a query must treat apart.

use super::*;

pub(super) fn is_remote_config_key(key: &str) -> bool {
    key.get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("remote."))
}

pub(super) fn is_rewrite_or_include_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    (lower.starts_with("url.")
        && (lower.ends_with(".insteadof") || lower.ends_with(".pushinsteadof")))
        || lower == "include.path"
        || (lower.starts_with("includeif.") && lower.ends_with(".path"))
}

pub(in super::super) fn is_repository_context_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "core.bare" | "core.worktree" | "core.repositoryformatversion"
    ) || lower.starts_with("extensions.")
}

pub(super) fn selected_remote_option<'a>(key: &'a str, remote: &str) -> Option<&'a str> {
    if !is_remote_config_key(key) {
        return None;
    }
    let section = key.get(7..)?;
    let (name, option) = section.rsplit_once('.')?;
    (name == remote).then_some(option)
}
