//! Resolving the cleanup configuration within a budget.

use super::*;

/// The most the whole lookup may take; Git calls past it time out and the
/// working copy is kept.
const RESOLVE_BUDGET: Duration = Duration::from_secs(5);

/// The reason a Git failure keeps the working copy.
pub(super) fn git_reason(error: &crate::GitError, otherwise: &'static str) -> &'static str {
    if matches!(error, crate::GitError::TimedOut { .. }) {
        "git_timeout"
    } else {
        otherwise
    }
}

/// Decide where `[cleanup]` comes from, uncached, within
/// [`RESOLVE_BUDGET`]. At most about eight Git calls, all read-only and
/// without optional locks; nothing is fetched.
pub(crate) fn resolve(main_root: &Path) -> CleanupConfigResolution {
    crate::git::with_git_deadline(RESOLVE_BUDGET, || resolve_unbounded(main_root))
}

fn resolve_unbounded(main_root: &Path) -> CleanupConfigResolution {
    let repo = crate::GitRepo::at_known_root(main_root);
    // `origin/HEAD` only: the checked-out branch's upstream could be an
    // unmerged branch, another remote or a local branch.
    let (default_ref, default_commit) = match repo.origin_head_default_checked() {
        Ok(Some(found)) => found,
        Ok(None) => return CleanupConfigResolution::working_copy("no_default_branch"),
        Err(error) => {
            return CleanupConfigResolution::working_copy(git_reason(
                &error,
                "default_branch_unreadable",
            ));
        }
    };
    let mut resolution = CleanupConfigResolution {
        default_ref: Some(default_ref.clone()),
        default_commit: Some(default_commit.clone()),
        ..CleanupConfigResolution::working_copy("same")
    };
    let keep = |mut resolution: CleanupConfigResolution, reason: &'static str| {
        resolution.reason = reason;
        resolution
    };
    let head = match repo.head_commit() {
        Ok(head) => head,
        Err(error) => return keep(resolution, git_reason(&error, "head_unreadable")),
    };
    // Every format twin (#1223), at HEAD and at the default branch, in one
    // batch: a twin added, removed or changed anywhere counts.
    let relpaths = aethyme_config::candidate_relpaths("config");
    let queries = relpaths
        .iter()
        .map(|relpath| (head.as_str(), relpath.as_str()))
        .chain(
            relpaths
                .iter()
                .map(|relpath| (default_commit.as_str(), relpath.as_str())),
        )
        .collect::<Vec<_>>();
    let objects = match repo.objects_at_many(&queries) {
        Ok(objects) if objects.len() == queries.len() => objects,
        Ok(_) => return keep(resolution, "default_branch_unreadable"),
        Err(error) => return keep(resolution, git_reason(&error, "default_branch_unreadable")),
    };
    let (at_head, at_default) = objects.split_at(relpaths.len());
    if at_head == at_default {
        return resolution;
    }
    resolution.default_differs = true;
    // The working copy, by blob id with its path's filters applied (a
    // checkout that converts line endings is not a local edit).
    let mut stamps = Vec::with_capacity(relpaths.len());
    for relpath in &relpaths {
        match stamp(&repo, main_root, relpath) {
            Ok(found) => stamps.push(found),
            Err(reason) => return keep(resolution, reason),
        }
    }
    let working = stamps
        .iter()
        .map(|stamp| stamp.as_ref().map(|stamp| stamp.blob.clone()))
        .collect::<Vec<_>>();
    if working.as_slice() == at_default {
        // Edited or not, the working copy already says what the default
        // branch says.
        resolution.default_differs = false;
        return resolution;
    }
    if working.as_slice() != at_head {
        return keep(resolution, "local_edit");
    }
    match repo.is_ancestor_checked(&head, &default_commit) {
        Ok(true) => {}
        Ok(false) => return keep(resolution, "diverged"),
        Err(error) => return keep(resolution, git_reason(&error, "default_branch_unreadable")),
    }
    let text = match repo.config_at_resolved_commit_checked(&default_commit, "config") {
        Ok(Some(text)) => match text.toml_text() {
            Ok(toml) => Some(toml.into_owned()),
            Err(_) => return keep(resolution, "default_branch_unparsable"),
        },
        Ok(None) => None,
        Err(crate::GitError::Config(_)) => return keep(resolution, "default_branch_unparsable"),
        Err(error) => return keep(resolution, git_reason(&error, "default_branch_unreadable")),
    };
    let label = PathBuf::from(format!(
        "{default_ref}:{}/config",
        aethyme_config::CONFIG_DIR
    ));
    if let Some(text) = &text
        && validate_cleanup_table(&label, text).is_err()
    {
        return keep(resolution, "default_branch_unparsable");
    }
    resolution.source = CleanupConfigSource::DefaultBranch { text, label };
    resolution.reason = "default_branch";
    resolution.working_stamps = stamps;
    resolution
}
