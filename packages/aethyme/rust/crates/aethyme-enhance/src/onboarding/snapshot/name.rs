//! The repository's name from its remote or path.

use super::*;

pub(in crate::onboarding) fn canonical_remote_repository_name(repo_path: &Path) -> Option<String> {
    let remotes = run_git(repo_path, &["remote"])?
        .lines()
        .filter(|remote| !remote.is_empty())
        .map(str::to_string)
        .collect::<Vec<_>>();
    let remote = if remotes.iter().any(|remote| remote == "origin") {
        "origin"
    } else if remotes.len() == 1 {
        remotes[0].as_str()
    } else {
        return None;
    };
    let url = run_git(repo_path, &["remote", "get-url", remote])?;
    repository_name_from_remote_url(url.trim())
}

pub(in crate::onboarding) fn repository_name_from_remote_url(url: &str) -> Option<String> {
    let without_query = url.split(['?', '#']).next()?.trim_end_matches(['/', '\\']);
    let name = without_query.rsplit(['/', ':', '\\']).next()?;
    let name = name.strip_suffix(".git").unwrap_or(name);
    (!name.is_empty() && !matches!(name, "." | "..")).then(|| name.to_string())
}

pub(in crate::onboarding) fn path_file_name(path: &Path) -> Option<String> {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
}
