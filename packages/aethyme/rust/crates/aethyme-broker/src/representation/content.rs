//! Whether a base holds the content of a session.

use super::*;

/// The net content a session produced between `base` and `head`.
pub fn session_content(
    repo: &GitRepo,
    base: &str,
    head: &str,
) -> Result<SessionContent, BrokerOpError> {
    let changed = repo
        .changed_between_all_paths(base, head)
        .map_err(|source| BrokerOpError::RepresentationUnavailable {
            reason: format!("cannot diff {} to {}: {source}", short(base), short(head)),
        })?;

    // One `cat-file` for the whole diff, not one `rev-parse` per path. The
    // cleanup plan behind `broker status` builds this map for every retained
    // worktree on every call, so a repository holding thirty sessions with
    // ~46k changed paths between them was forking ~46k processes to answer a
    // question one process can answer. The candidate search in `find_landing`
    // was batched for the same reason (#408); this is the other half.
    let wanted = repo
        .objects_at_many(
            &changed
                .iter()
                .map(|path| (head, path.as_str()))
                .collect::<Vec<_>>(),
        )
        .map_err(|source| BrokerOpError::RepresentationUnavailable {
            reason: format!("cannot read session content at {}: {source}", short(head)),
        })?;

    Ok(SessionContent {
        base: base.to_string(),
        head: head.to_string(),
        paths: changed.into_iter().zip(wanted).collect(),
    })
}

/// Whether `target` — a fixed historical commit — holds the session's content.
pub fn content_at(
    repo: &GitRepo,
    content: &SessionContent,
    target: &str,
) -> Result<ContentVerdict, BrokerOpError> {
    let found = repo
        .objects_at_many(
            &content
                .paths
                .keys()
                .map(|path| (target, path.as_str()))
                .collect::<Vec<_>>(),
        )
        .map_err(|source| BrokerOpError::RepresentationUnavailable {
            reason: format!("cannot read session content at {}: {source}", short(target)),
        })?;

    // Batched, so every path is read before the first mismatch is reported;
    // the comparison still stops at the first mismatch, in the same order, so
    // the path named in `Absent` is unchanged. A read failure propagates
    // rather than reading as "absent": a failed read must never be able to
    // assert that a worktree holds nothing worth keeping.
    for ((path, wanted), found) in content.paths.iter().zip(found) {
        if &found != wanted {
            return Ok(ContentVerdict::Absent {
                path: path.clone(),
                wanted: wanted.clone(),
                found,
            });
        }
    }
    if !tree_entries_equal(repo, content, target)? {
        return Ok(ContentVerdict::TreeEntryMismatch {
            paths: content.paths.keys().cloned().collect(),
        });
    }
    Ok(ContentVerdict::Present)
}

/// Object identity omits executable bits and the distinction between a blob
/// stored as a regular file or a symlink. Verify complete tree entries only
/// after the inexpensive batched object comparison finds a prospective match.
pub(super) fn tree_entries_equal(
    repo: &GitRepo,
    content: &SessionContent,
    target: &str,
) -> Result<bool, BrokerOpError> {
    repo.paths_equal(
        &content.head,
        target,
        &content.paths.keys().cloned().collect::<Vec<_>>(),
    )
    .map_err(|source| {
        if matches!(&source, crate::GitError::TimedOut { .. }) {
            landing_search_budget_expired(format!(
                "while verifying committed entry modes: {source}"
            ))
        } else {
            BrokerOpError::RepresentationUnavailable {
                reason: format!("cannot verify committed entry types and modes: {source}"),
            }
        }
    })
}
