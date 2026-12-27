//! Why ignored content keeps a checkout, from status output.

use super::*;

/// The ignored-content verdict ([`ignored_content_reason`]) over the `!!`
/// records of a combined status listing: the same root check, budget,
/// limits and per-entry classification.
pub(super) fn ignored_reason_from_status(
    worktree: &Path,
    records: &[(&str, &str)],
    policy: &AutoCleanupPolicy,
    unknown_directories: UnknownIgnoredDirectories,
) -> Result<Option<String>, String> {
    let _span = crate::phase_telemetry::span("proof_ignored_check");
    let deadline = Instant::now() + IGNORED_PATH_LISTING_BUDGET;
    crate::git::ignored_listing_preflight()?;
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
    let ignored = records
        .iter()
        .filter(|(code, _)| *code == "!!")
        .map(|(_, path)| *path)
        .collect::<Vec<_>>();
    if ignored.len() > PROOF_IGNORED_ENTRY_LIMIT {
        return Err(format!(
            "more than {PROOF_IGNORED_ENTRY_LIMIT} ignored paths; ignored content is unknown"
        ));
    }
    let mut released_by_file_pattern = false;
    let mut released_empty_directories = 0_usize;
    // One budget for every walk of this re-check, which runs under the
    // repository-wide lifecycle claim: never more than its entries in all,
    // never past the listing's deadline.
    let mut walk_budget = EmptyDirectoryWalkBudget::new(
        EMPTY_IGNORED_DIRECTORY_ENTRY_LIMIT,
        crate::git::active_git_deadline().map_or(deadline, |active| active.min(deadline)),
    );
    for relative in ignored {
        ensure_ignored_content_before(deadline)?;
        if relative.len() > PROOF_IGNORED_PATH_BYTES {
            return Err(format!(
                "an ignored path longer than {PROOF_IGNORED_PATH_BYTES} bytes"
            ));
        }
        // A classification error keeps the checkout, exactly as
        // `ignored_content_blockers` reports it.
        let verdict = classify_ignored_entry(worktree, relative, policy).and_then(
            |(classification, rule)| {
                match rule {
                    IgnoredEntryRule::FilePattern => released_by_file_pattern = true,
                    IgnoredEntryRule::ProtectedRefusal => crate::phase_telemetry::add(
                        "cleanup_regenerable_protected_refused",
                        Duration::ZERO,
                    ),
                    IgnoredEntryRule::Other => {}
                }
                if unknown_directories == UnknownIgnoredDirectories::ReleaseWhenEmpty
                    && matches!(classification, RecoveryIgnoredClassification::Preserve(_))
                    && {
                        let _walk =
                            crate::phase_telemetry::span("proof_empty_ignored_directory_walk");
                        ignored_directory_holds_no_files(worktree, relative, &mut walk_budget)
                    }
                {
                    released_empty_directories += 1;
                    return Ok(());
                }
                ignored_verdict(relative, classification)
            },
        );
        ensure_ignored_content_before(deadline)?;
        if let Err(reason) = verdict {
            return Ok(Some(format!(
                "ignored content requires explicit cleanup: {reason}"
            )));
        }
    }
    if released_by_file_pattern {
        crate::phase_telemetry::add("cleanup_checkout_released_by_file_pattern", Duration::ZERO);
    }
    for _ in 0..released_empty_directories {
        crate::phase_telemetry::add("proof_empty_ignored_directory_released", Duration::ZERO);
    }
    Ok(None)
}
