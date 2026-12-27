//! Walking candidate commits in bounded batches.

use super::*;

pub(super) fn find_landing_with_limits_cached(
    repo: &GitRepo,
    content: &SessionContent,
    branch_tip: &str,
    cap: usize,
    limits: LandingSearchLimits,
    patch_cache: &mut crate::git::PatchIdCache,
) -> Result<LandingSearch, BrokerOpError> {
    let LandingSearchLimits {
        deadline,
        query_budget,
        candidate_list_byte_budget,
    } = limits;
    if content.is_empty() {
        return Ok(LandingSearch {
            outcome: LandingOutcome::NothingToRepresent,
            examined: 0,
            truncated: false,
        });
    }

    let unavailable = |what: String| BrokerOpError::RepresentationUnavailable { reason: what };
    if Instant::now() >= deadline {
        return Err(landing_search_budget_expired(
            "before reading its base snapshot",
        ));
    }

    let query_limit_error = |needed| {
        unavailable(format!(
            "exact-content landing search needs {needed} candidate/path queries; the limit is {query_budget}"
        ))
    };
    if content.paths.len() > query_budget {
        return Err(query_limit_error(content.paths.len()));
    }
    if content.paths.len() > crate::git::MAX_GIT_BATCH_QUERY_COUNT {
        return Err(unavailable(format!(
            "landing snapshot needs {} paths; Git batch limit is {}",
            content.paths.len(),
            crate::git::MAX_GIT_BATCH_QUERY_COUNT
        )));
    }

    // Content already at the session's own base means the session changed
    // nothing the branch lacks. Naming a landing commit here would be a lie
    // about which commit carried the work.
    if content_at(repo, content, &content.base)?.is_present() {
        return Ok(LandingSearch {
            outcome: LandingOutcome::NothingToRepresent,
            examined: 0,
            truncated: false,
        });
    }

    let candidates = repo
        .commits_between_oldest_bounded(&content.base, branch_tip, candidate_list_byte_budget)
        .map_err(|source| {
            unavailable(format!(
                "cannot list commits {}..{}: {source}",
                short(&content.base),
                short(branch_tip)
            ))
        })?;

    let truncated = candidates.len() > cap;
    let window = &candidates[..candidates.len().min(cap)];
    let paths = content.paths.iter().collect::<Vec<_>>();
    let mut best: Option<(String, usize, String)> = None;
    let mut examined = 0;
    let mut batch_limit = CANDIDATE_BATCH;
    let batch_max = candidate_batch_max(content.paths.keys());

    // Charge only candidates actually read, including the base above. Reserving
    // the entire possible window rejects early matches merely because unrelated
    // history followed them. Shrink the final batch to the remaining budget;
    // exhaustion is unavailable, never evidence that the work did not land.
    while examined < window.len() {
        let spent = landing_query_count(examined, paths.len())
            .ok_or_else(|| unavailable("landing candidate/path query count overflowed".into()))?;
        let batch_len = ((query_budget - spent) / paths.len())
            .min(crate::git::MAX_GIT_BATCH_QUERY_COUNT / paths.len())
            .min(batch_limit)
            .min(window.len() - examined);
        if batch_len == 0 {
            let needed = spent.checked_add(paths.len()).ok_or_else(|| {
                unavailable("landing candidate/path query count overflowed".into())
            })?;
            return Err(query_limit_error(needed));
        }
        let batch = &window[examined..examined + batch_len];
        if Instant::now() >= deadline {
            return Err(landing_search_budget_expired(format!(
                "after {} of {} candidate commits",
                examined,
                window.len()
            )));
        }
        crate::phase_telemetry::add("landing_search_candidate_batch", Duration::ZERO);
        let matches = matching_path_prefixes(repo, batch, &paths)
            .map_err(|source| unavailable(format!("cannot read candidate content: {source}")))?;
        for (offset, (candidate, matched)) in batch.iter().zip(matches).enumerate() {
            let position = examined + offset;
            if matched == paths.len() && tree_entries_equal(repo, content, candidate)? {
                return Ok(LandingSearch {
                    outcome: LandingOutcome::Landed(Landing {
                        commit: candidate.clone(),
                        subject: subject(repo, candidate),
                        position,
                        paths: paths.len(),
                        evidence: LandingEvidence::Content,
                    }),
                    examined: position + 1,
                    truncated: false,
                });
            }
            if matched == paths.len() {
                // Blob equality alone does not establish any complete entry match.
                continue;
            }
            if best.as_ref().is_none_or(|(_, prev, _)| matched > *prev) {
                best = Some((candidate.clone(), matched, paths[matched].0.clone()));
            }
        }
        examined += batch.len();
        batch_limit = batch_limit
            .saturating_mul(CANDIDATE_BATCH_GROWTH)
            .min(batch_max);
    }

    // A truncated window says nothing about the history beyond it, and the
    // patch comparison would have to read all of that history.
    if !truncated
        && let Some((commit, position)) =
            patch_landing_cached(repo, content, branch_tip, window, patch_cache)?
    {
        // Patch IDs nominate a candidate; only exact entries on every changed
        // path can establish that the fixed commit carries this session's work.
        if tree_entries_equal(repo, content, &commit)? {
            return Ok(LandingSearch {
                outcome: LandingOutcome::Landed(Landing {
                    subject: subject(repo, &commit),
                    commit,
                    position,
                    paths: paths.len(),
                    evidence: LandingEvidence::PatchEquivalent,
                }),
                examined: window.len(),
                truncated: false,
            });
        }
    }

    Ok(LandingSearch {
        outcome: LandingOutcome::NotFound {
            closest: best.filter(|(_, matched, _)| *matched > 0).map(
                |(commit, matched_paths, missing_path)| Closest {
                    subject: subject(repo, &commit),
                    commit,
                    matched_paths,
                    missing_path,
                },
            ),
        },
        examined: window.len(),
        truncated,
    })
}
