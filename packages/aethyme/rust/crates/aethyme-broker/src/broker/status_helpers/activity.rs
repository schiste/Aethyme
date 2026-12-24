//! When a worktree was last active.

use super::*;

/// Newest mtime among the worktree's per-worktree git metadata (`index`,
/// `HEAD` under `<main>/.git/worktrees/<name>/`) — updated by any staging,
/// commit, or checkout the agent performs. Content-free by design (the
/// vendor-artifact decision allows metadata only).
pub(in super::super) fn worktree_activity_ms(main_root: &Path, session: &Session) -> Option<i64> {
    let name = Path::new(&session.worktree_path).file_name()?;
    let meta_dir = main_root.join(".git/worktrees").join(name);
    let mut newest: Option<i64> = None;
    for file in ["index", "HEAD"] {
        if let Ok(meta) = std::fs::metadata(meta_dir.join(file))
            && let Ok(mtime) = meta.modified()
            && let Ok(dur) = mtime.duration_since(std::time::UNIX_EPOCH)
        {
            let ms = dur.as_millis() as i64;
            newest = Some(newest.map_or(ms, |n: i64| n.max(ms)));
        }
    }
    newest
}

/// Checked activity evidence for an abandonment decision. A missing checkout
/// retains the age-only rule, but an existing checkout with unreadable Git
/// metadata must remain protected rather than looking maximally old.
pub(crate) fn checked_worktree_activity(
    main_root: &Path,
    session: &Session,
) -> Result<Option<crate::worktree_status_activity::WorktreeActivity>, std::io::Error> {
    Ok(checked_worktree_metadata_ms(main_root, session)?
        .map(|metadata_ms| probed_worktree_activity(session, metadata_ms)))
}

/// The Git index and `HEAD` half of [`checked_worktree_activity`]: file
/// metadata only, no Git call.
pub(in super::super) fn checked_worktree_metadata_ms(
    main_root: &Path,
    session: &Session,
) -> Result<Option<i64>, std::io::Error> {
    let worktree = Path::new(&session.worktree_path);
    match std::fs::symlink_metadata(worktree) {
        Ok(metadata) if metadata.file_type().is_dir() => {}
        Ok(_) => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "recorded worktree path is not a directory",
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }

    let git_dir = crate::git::checked_worktree_git_dir(worktree)?.ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "existing worktree has no resolvable Git metadata directory",
        )
    })?;
    let expected_common_dir =
        crate::git::checked_worktree_git_dir(main_root)?.ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "primary checkout has no resolvable Git metadata directory",
            )
        })?;
    let actual_common_dir = checked_git_common_dir(&git_dir)?;
    let expected_common_dir = checked_git_common_dir(&expected_common_dir)?;
    if actual_common_dir != expected_common_dir {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "recorded worktree belongs to a different Git repository",
        ));
    }

    let mut newest: Option<i64> = None;
    for file in ["index", "HEAD"] {
        let path = git_dir.join(file);
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_file() => metadata,
            Ok(_) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!(
                        "Git worktree metadata is not a regular file: {}",
                        path.display()
                    ),
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let mtime = metadata.modified()?;
        let duration = mtime
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|error| {
                std::io::Error::new(std::io::ErrorKind::InvalidData, error.to_string())
            })?;
        let millis = i64::try_from(duration.as_millis()).unwrap_or(i64::MAX);
        newest = Some(newest.map_or(millis, |known| known.max(millis)));
    }
    newest.map(Some).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "existing worktree has no readable Git activity metadata",
        )
    })
}

/// The changed-file half of [`checked_worktree_activity`]: one `git status`.
/// Deep edits touch neither the index nor any directory above them: the
/// changed files' own modification times (and their parents') count too.
/// A status call that times out or reaches its cap without evidence
/// leaves the index and HEAD evidence alone (counted).
fn probed_worktree_activity(
    session: &Session,
    metadata_ms: i64,
) -> crate::worktree_status_activity::WorktreeActivity {
    let status = crate::worktree_status_activity::status_activity(
        Path::new(&session.worktree_path),
        crate::worktree_status_activity::STATUS_ACTIVITY_BUDGET,
        crate::worktree_status_activity::STATUS_ACTIVITY_PATH_CAP,
    );
    if status.newest_ms.is_none() && !status.complete {
        crate::phase_telemetry::add(
            "worktree_activity_status_fallback",
            std::time::Duration::ZERO,
        );
    }
    crate::worktree_status_activity::WorktreeActivity {
        metadata_ms,
        status,
    }
}
