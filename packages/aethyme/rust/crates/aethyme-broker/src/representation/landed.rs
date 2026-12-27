//! Whether the work of a session landed.

use super::*;

/// Where a head's work is measured from: where it diverged from `target`.
///
/// Deliberately not the session's recorded start. A worktree can be adopted
/// by a second session while holding the first one's unlanded commits; the
/// second session then changed nothing *itself*, and measuring from its start
/// would call a checkout holding lost-if-removed work "no net change". The
/// divergence point counts every commit the head holds that `target` lacks,
/// which is the question both a recording and a removal have to answer.
pub fn landing_base(repo: &GitRepo, head: &str, target: &str) -> Result<String, BrokerOpError> {
    Ok(repo.merge_base(head, target)?)
}

/// Whether `head`'s work landed on `target`: the one predicate behind the
/// representation scan, the cleanup audit and the cleanup plan (#408).
///
/// Tried in order of cost: ancestry, then the content and patch-equivalence
/// search of [`find_landing`] over at most [`DEFAULT_SEARCH_CAP`] commits the
/// target gained since the two diverged (see [`landing_base`]). Every positive names
/// fixed commits, so it stays true as the target advances; a negative only
/// means nothing proved it.
pub fn work_landed(
    repo: &GitRepo,
    head: &str,
    target: &str,
) -> Result<LandingVerdict, BrokerOpError> {
    work_landed_within(repo, head, target, None)
}

/// [`work_landed`], failing with [`BrokerOpError::RepresentationUnavailable`]
/// once `deadline` passes during the content search. A search the deadline
/// stopped proved nothing, so it can never read as landed.
pub fn work_landed_within(
    repo: &GitRepo,
    head: &str,
    target: &str,
    deadline: Option<std::time::Instant>,
) -> Result<LandingVerdict, BrokerOpError> {
    work_landed_with_profile(
        repo,
        head,
        target,
        LandingSearchProfile::default(),
        deadline,
    )
}

/// Reuse a complete verdict for an exact immutable commit pair and search
/// profile. Non-OID inputs use the ordinary path without caching; cleanup
/// callers pass full commit OIDs captured from their target snapshots.
pub(crate) fn work_landed_with_cache(
    repo: &GitRepo,
    head: &str,
    target: &str,
    deadline: Option<std::time::Instant>,
    profile: LandingSearchProfile,
    cache: &mut LandingVerdictCache,
) -> Result<LandingVerdict, BrokerOpError> {
    let _span = crate::phase_telemetry::span("landing_search");
    let (Some(head_oid), Some(target_oid)) = (full_commit_oid(head), full_commit_oid(target))
    else {
        return work_landed_with_profile(repo, head, target, profile, deadline);
    };
    let repository_root = repo.root().to_path_buf();
    let reused = |hit: bool| {
        crate::phase_telemetry::add(
            if hit {
                "landing_search_verdict_cache_hit"
            } else {
                "landing_search_verdict_cache_miss"
            },
            std::time::Duration::ZERO,
        );
    };

    if repo.is_ancestor(&head_oid, &target_oid) {
        let key = LandingCacheKey {
            repository_root,
            head: head_oid,
            source_base: None,
            target: target_oid,
            profile,
        };
        if let Some(verdict) = cache.get(&key) {
            return Ok(verdict);
        }
        let verdict = LandingVerdict::Landed {
            evidence: LandingEvidence::Ancestry,
            landed_by: None,
        };
        cache.insert_complete(key, &verdict);
        return Ok(verdict);
    }

    let base = landing_base(repo, &head_oid, &target_oid)?;
    let key = LandingCacheKey {
        repository_root,
        head: head_oid.clone(),
        source_base: Some(base.clone()),
        target: target_oid.clone(),
        profile,
    };
    if let Some(verdict) = cache.get(&key) {
        reused(true);
        return Ok(verdict);
    }
    reused(false);

    let verdict = work_landed_from_base(
        repo,
        &head_oid,
        &target_oid,
        &base,
        profile,
        deadline,
        &mut cache.patch_ids,
    )?;
    cache.insert_complete(key, &verdict);
    Ok(verdict)
}
