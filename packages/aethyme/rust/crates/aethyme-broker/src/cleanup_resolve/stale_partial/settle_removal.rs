//! Settling one staging directory.

use super::*;

pub(super) fn settle_one(
    repository: &GitRepo,
    partial: &Path,
    plan: &CleanupResolvePlan,
    deadline: Option<Instant>,
    spare: bool,
) -> Result<Staging, String> {
    let Ok(metadata) = std::fs::symlink_metadata(partial) else {
        return Ok(Staging::Use);
    };
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Ok(Staging::Use);
    }
    // Never the recursive removal: this succeeds only on an empty directory,
    // which a stop between creating it and writing its record leaves.
    if std::fs::remove_dir(partial).is_ok() {
        count("recovery_archive_stale_partial_removed");
        return Ok(Staging::Use);
    }
    let Ok((record, _)) = read_retirement_archive_record(partial) else {
        if remove_only_a_cut_short_record(partial) {
            count("recovery_archive_stale_partial_removed");
        }
        return Ok(Staging::Use);
    };
    if record.schema_version != PINNED_RETIREMENT_ARCHIVE_RECORD_SCHEMA_VERSION
        || record.session_id != plan.session_id
        || record.worktree_path != plan.worktree_path
        || record.branch_ref != plan.branch_ref
        // The apply verifies or restarts it; spare staging it never opens.
        || (!spare && verify_retirement_archive_record_for_content_identity(partial, plan).is_ok())
    {
        return Ok(Staging::Use);
    }

    let _span = crate::phase_telemetry::span("recovery_archive_apply_stale_partial");
    let removed = prove_recorded_tips_held(repository, &record, plan, deadline)
        .and_then(|()| prove_partial_held_by_checkout(partial, plan, deadline))
        .and_then(|tree| {
            let git_deadline = proof_git_deadline(deadline)?;
            let refs = record.prerequisite_refs.as_deref().unwrap_or_default();
            if !list_recovery_prerequisite_refs(repository, refs, git_deadline)
                .map_err(|reason| {
                    if reason == MALFORMED_PREREQUISITE_NAMESPACE {
                        Unproven::Fact(reason)
                    } else {
                        Unproven::Operational(reason)
                    }
                })?
                .is_empty()
            {
                return Err(Unproven::Fact(
                    "one or more of its prerequisite refs exist".into(),
                ));
            }
            ensure_auto_retirement_staging_reserve(
                if spare { None } else { deadline },
                plan.session_id,
            )
            .map_err(|error| Unproven::Operational(error.to_string()))?;
            remove_proven_partial(partial, &tree, deadline)
        });
    match removed {
        Ok(()) => {
            count("recovery_archive_stale_partial_removed");
            Ok(Staging::Use)
        }
        Err(Unproven::Fact(reason)) => {
            count("recovery_archive_stale_partial_kept");
            Ok(Staging::Kept(reason))
        }
        Err(Unproven::Operational(reason)) => {
            count("recovery_archive_stale_partial_undecided");
            Err(format!(
                "earlier staging could not be judged and was retained: {reason}"
            ))
        }
    }
}

fn count(name: &'static str) {
    crate::phase_telemetry::add(name, Duration::ZERO);
}

pub(super) fn check_time(deadline: Option<Instant>) -> Result<(), Unproven> {
    check_archive_deadline(deadline, "earlier staging proof").map_err(Unproven::Operational)
}

pub(super) fn proof_git_deadline(deadline: Option<Instant>) -> Result<Instant, Unproven> {
    let git_deadline = recovery_bundle_deadline().map_err(Unproven::Operational)?;
    Ok(effective_archive_deadline(deadline)
        .map_or(git_deadline, |deadline| deadline.min(git_deadline)))
}
