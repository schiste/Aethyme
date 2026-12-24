//! Preservation refs, remote head and verification.

use super::*;

pub(super) fn create_preservation_refs(
    repo: &aethyme_broker::GitRepo,
    refs: &[EnrollmentPreservationRef],
) -> Result<(), String> {
    for preserved in refs {
        let branch = preserved
            .ref_name
            .strip_prefix("refs/heads/")
            .ok_or_else(|| format!("unsafe preservation ref {}", preserved.ref_name))?;
        match repo.resolve_ref(&preserved.ref_name) {
            Some(current) if current == preserved.target_sha => {}
            Some(current) => {
                return Err(format!(
                    "preservation ref {} moved from reviewed {} to {current}; no shared ref was changed",
                    preserved.ref_name, preserved.target_sha
                ));
            }
            None => repo
                .update_branch_ref(branch, &preserved.target_sha)
                .map_err(|error| {
                    format!("create preservation ref {}: {error}", preserved.ref_name)
                })?,
        }
    }
    Ok(())
}

/// Make sure submit has a fetched default branch to verify against. The
/// session is cut from the reviewed base explicitly, but a non-promoting
/// submit finds its base through `refs/remotes/<remote>/HEAD`; without it, it
/// falls back to the integration branch and would create it. A clone records
/// the pointer, so this only fills a missing one. An existing value is left
/// alone: if it names another branch, the gated tree differs from the
/// enrollment commit's tree and publication refuses rather than pushing.
pub(super) fn ensure_remote_head(
    repo: &aethyme_broker::GitRepo,
    main_root: &Path,
    journal: &EnrollmentJournal,
) -> Result<(), String> {
    let remote = &journal.remote_base.remote;
    let head = format!("refs/remotes/{remote}/HEAD");
    if repo.symbolic_ref(&head).is_some() {
        return Ok(());
    }
    let default_name = journal
        .remote_base
        .default_branch_ref
        .strip_prefix("refs/heads/")
        .ok_or("reviewed remote default is not under refs/heads")?;
    run_git(
        main_root,
        &[
            "symbolic-ref",
            &head,
            &format!("refs/remotes/{remote}/{default_name}"),
        ],
    )
}

/// An older binary at the `promoted` phase recorded its promotion commit as
/// `publication_sha` and may have pushed it before crashing. When the remote
/// default branch names that commit, it counts as this enrollment's
/// publication only if it is exactly the reviewed base plus the verified
/// enrollment tree. Anything else refuses with the evidence; nothing is
/// pushed either way.
pub(super) fn legacy_promotion_on_remote(
    repo: &aethyme_broker::GitRepo,
    main_root: &Path,
    journal: &EnrollmentJournal,
    commit: &str,
) -> Result<Option<String>, String> {
    let Some(promotion) = journal.publication_sha.as_deref() else {
        return Ok(None);
    };
    if journal.phase != EnrollmentPhase::Promoted || promotion == commit {
        return Ok(None);
    }
    let advertised = repo
        .remote_default_branch(&journal.remote_base.remote)
        .map_err(|error| format!("revalidate enrollment upstream: {error}"))?;
    if advertised.sha != promotion {
        return Ok(None);
    }
    let first_parent = git_output(main_root, &["rev-parse", &format!("{promotion}^1")]).ok();
    let same_tree = git_output(main_root, &["rev-parse", &format!("{promotion}^{{tree}}")])
        .ok()
        .zip(git_output(main_root, &["rev-parse", &format!("{commit}^{{tree}}")]).ok())
        .is_some_and(|(left, right)| left == right);
    if first_parent.as_deref() == Some(journal.remote_base.exact_sha.as_str()) && same_tree {
        return Ok(Some(promotion.to_string()));
    }
    Err(format!(
        "the remote default branch is at {promotion}, which an older Aethyme version recorded as this \
         enrollment's promotion commit, but it is not exactly the reviewed base {} plus the verified \
         enrollment tree of {commit}; nothing was pushed. Inspect it with `git log --oneline {}..{promotion}` \
         and `git diff {commit} {promotion}`, finish the enrollment with the Aethyme version that started it, \
         or repair the remote and regenerate `aethyme deploy plan --repo .`",
        journal.remote_base.exact_sha, journal.remote_base.exact_sha
    ))
}

/// Run submit's gates on the exact enrollment commit without promoting it,
/// and return the queue entry that vouches for it.
pub(super) fn verify_enrollment_commit(
    broker: &mut aethyme_broker::Broker,
    session_id: i64,
    commit: &str,
) -> Result<i64, String> {
    let outcome = broker
        .submit_expecting_head(session_id, aethyme_broker::CachePolicy::Use, commit)
        .map_err(|error| format!("submit reviewed enrollment: {error}"))?;
    if !outcome.conflicts.is_empty() {
        return Err(format!(
            "reviewed enrollment conflicted on {}; inspect the session before recovery",
            outcome.conflicts.join(", ")
        ));
    }
    let vouched = broker
        .entry_vouching_for_commit(outcome.entry.id, session_id, commit)
        .map_err(|error| format!("inspect enrollment queue entry: {error}"))?;
    if vouched.is_none() {
        return Err(format!(
            "enrollment queue entry {} is {}; publication requires a verified entry for {commit}",
            outcome.entry.id,
            outcome.entry.status.as_str()
        ));
    }
    Ok(outcome.entry.id)
}
