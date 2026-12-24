//! Judging from a base under a profile.

use super::*;

pub(super) fn full_commit_oid(value: &str) -> Option<String> {
    matches!(value.len(), 40 | 64)
        .then_some(value)
        .filter(|value| value.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .map(str::to_ascii_lowercase)
}

pub(super) fn work_landed_with_profile(
    repo: &GitRepo,
    head: &str,
    target: &str,
    profile: LandingSearchProfile,
    deadline: Option<std::time::Instant>,
) -> Result<LandingVerdict, BrokerOpError> {
    if repo.is_ancestor(head, target) {
        return Ok(LandingVerdict::Landed {
            evidence: LandingEvidence::Ancestry,
            landed_by: None,
        });
    }
    let base = landing_base(repo, head, target)?;
    work_landed_from_base(
        repo,
        head,
        target,
        &base,
        profile,
        deadline,
        &mut Default::default(),
    )
}

pub(super) fn work_landed_from_base(
    repo: &GitRepo,
    head: &str,
    target: &str,
    base: &str,
    profile: LandingSearchProfile,
    deadline: Option<std::time::Instant>,
    patch_cache: &mut crate::git::PatchIdCache,
) -> Result<LandingVerdict, BrokerOpError> {
    let content = session_content(repo, base, head)?;
    let search = find_landing_within_cached(
        repo,
        &content,
        target,
        profile.candidate_cap,
        deadline,
        patch_cache,
    )?;
    Ok(match search.outcome {
        LandingOutcome::NothingToRepresent => LandingVerdict::Landed {
            evidence: LandingEvidence::NoNetChange,
            landed_by: None,
        },
        LandingOutcome::Landed(landing) => LandingVerdict::Landed {
            evidence: landing.evidence,
            landed_by: Some(landing.commit),
        },
        LandingOutcome::NotFound { .. } => LandingVerdict::NotLanded {
            examined: search.examined,
            truncated: search.truncated,
        },
    })
}
