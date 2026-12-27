//! The ignored content that blocks removal.

use super::*;

/// Shared ignored-content verdict for automatic and finish-time cleanup.
/// Callers still prove tracked cleanliness, ownership, liveness and delivery.
pub(crate) fn ignored_content_reason(
    worktree: &Path,
    policy: &AutoCleanupPolicy,
) -> Result<Option<String>, String> {
    let _span = crate::phase_telemetry::span("proof_ignored_check");
    Ok(ignored_content_blockers(worktree, policy, 1)?
        .into_iter()
        .next()
        .map(|(_, reason)| format!("ignored content requires explicit cleanup: {reason}")))
}

/// Up to `limit` ignored roots that keep the checkout, as
/// `(relative path, reason)`; a directory ends in `/`. Empty means every
/// ignored root is disposable under `policy`.
pub(crate) fn ignored_content_blockers(
    worktree: &Path,
    policy: &AutoCleanupPolicy,
    limit: usize,
) -> Result<Vec<(String, String)>, String> {
    let deadline = Instant::now() + IGNORED_PATH_LISTING_BUDGET;
    crate::git::with_git_deadline(IGNORED_PATH_LISTING_BUDGET, || {
        ensure_ignored_content_before(deadline)?;
        let expected_root = worktree
            .canonicalize()
            .map_err(|error| format!("cannot resolve cleanup checkout root: {error}"))?;
        let repo = GitRepo::discover(worktree).map_err(|error| error.to_string())?;
        let discovered_root = repo
            .root()
            .canonicalize()
            .map_err(|error| format!("cannot resolve discovered Git root: {error}"))?;
        if discovered_root != expected_root {
            return Err("Git resolved a different root than the cleanup checkout".into());
        }
        let ignored = repo
            .ignored_paths_readonly_until(deadline)
            .map_err(|error| error.to_string())?;
        // Git supplies ignored roots; never recursively walk their contents.
        // Keep every listed entry in the existing whole-checkout classifier:
        // typed protection here is only for future in-place artifact discovery.
        let mut blockers = Vec::new();
        let mut released_by_file_pattern = false;
        for entry in ignored {
            ensure_ignored_content_before(deadline)?;
            let relative = if entry.directory_marker {
                format!("{}/", entry.relative)
            } else {
                entry.relative
            };
            // A classification error keeps the checkout as a blocker, exactly
            // as `classify_ignored` reports it.
            let verdict = classify_ignored_entry(worktree, &relative, policy).and_then(
                |(classification, rule)| {
                    match rule {
                        IgnoredEntryRule::FilePattern => released_by_file_pattern = true,
                        IgnoredEntryRule::ProtectedRefusal => crate::phase_telemetry::add(
                            "cleanup_regenerable_protected_refused",
                            Duration::ZERO,
                        ),
                        IgnoredEntryRule::Other => {}
                    }
                    ignored_verdict(&relative, classification)
                },
            );
            ensure_ignored_content_before(deadline)?;
            if let Err(reason) = verdict {
                blockers.push((relative, reason));
                if blockers.len() >= limit.max(1) {
                    break;
                }
            }
        }
        ensure_ignored_content_before(deadline)?;
        if blockers.is_empty() && released_by_file_pattern {
            crate::phase_telemetry::add(
                "cleanup_checkout_released_by_file_pattern",
                Duration::ZERO,
            );
        }
        Ok(blockers)
    })
}

pub(super) fn ensure_ignored_content_before(deadline: Instant) -> Result<(), String> {
    let deadline =
        crate::git::active_git_deadline().map_or(deadline, |active| active.min(deadline));
    if Instant::now() >= deadline {
        Err("ignored-path classification exceeded its time budget".into())
    } else {
        Ok(())
    }
}
