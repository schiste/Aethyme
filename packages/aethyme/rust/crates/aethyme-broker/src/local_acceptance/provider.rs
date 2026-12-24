//! One full read of the provider.

use super::*;

// This is private. Fixtures can reach it only in this module's tests; incoming
// provider payloads never create a public current-authority constructor.
pub(super) struct ProviderFixture {
    pub(super) pr: serde_json::Value,
    pub(super) reviews: Vec<serde_json::Value>,
    pub(super) checks: Vec<serde_json::Value>,
    pub(super) aggregate: Option<String>,
}

type ProviderObservation = (
    ProviderDecision,
    Option<String>,
    Option<String>,
    Option<String>,
);

pub(super) fn read_provider(
    store: &CollaborationStore,
    broker: &mut Broker,
    carrier: &GitCarrier,
    binding: &AcceptanceBinding,
    intent: &Intent,
    fixture: Option<&ProviderFixture>,
) -> Result<ProviderObservation, AcceptanceError> {
    let s = &binding.spec;
    let physical = |hex: &str| -> Result<ObjectDigest, AcceptanceError> {
        let sid =
            aethyme_contracts::experimental_v0::SourceSnapshotId::parse(&format!("sha256:{hex}"))
                .map_err(|_| invalid("policy digest"))?;
        Ok(ObjectDigest::of_snapshot(&sid))
    };
    let config = archive::read_object(store, &physical(&s.config_digest)?)?;
    let mergify = s
        .mergify_digest
        .as_ref()
        .map(|h| archive::read_object(store, &physical(h)?).map_err(AcceptanceError::from))
        .transpose()?;
    let utf = std::str::from_utf8(&config).map_err(|_| invalid("policy UTF-8"))?;
    let review = crate::ReviewPolicy::from_config_text(utf)?;
    let publication = crate::ShipPublicationPolicy::from_config_text(utf)?;
    if ObjectDigest::of(&config).hex() != s.config_digest
        || mergify.as_ref().map(|b| ObjectDigest::of(b).hex()) != s.mergify_digest
    {
        return Err(invalid("pinned policy content"));
    }
    let (decision, accepted, digest) = match &s.route {
        ProviderRoute::GenericGit => {
            if review.enabled || publication.mode == crate::ShipPublicationMode::ReviewGated {
                return Err(invalid("generic mandatory review"));
            }
            let value = query_ref(carrier, &s.base_ref)?;
            let decision = if value.as_deref() == Some(&intent.spec.commit) {
                ProviderDecision::Accepted
            } else {
                ProviderDecision::Waiting
            };
            (
                decision,
                if decision == ProviderDecision::Accepted {
                    value
                } else {
                    None
                },
                None,
            )
        }
        ProviderRoute::Github { pull_request } | ProviderRoute::Mergify { pull_request, .. } => {
            let repo = &carrier.identity.repository_path;
            let reader = NativeReader {
                deadline: Instant::now() + Duration::from_secs(carrier.timeout),
            };
            let raw = match fixture {
                Some(f) => f.pr.clone(),
                None => reader.api(repo, &format!("pulls/{pull_request}"))?,
            };
            pr_subject(
                &raw,
                repo,
                *pull_request,
                &intent.spec.commit,
                s.base_ref
                    .strip_prefix("refs/heads/")
                    .ok_or_else(|| invalid("base"))?,
            )?;
            let (mut decision, accepted) = provider_decision(&raw, &s.route)?;
            if decision == ProviderDecision::Accepted && review.enabled {
                let (reviews, checks) = if let Some(f) = fixture {
                    (f.reviews.clone(), f.checks.clone())
                } else {
                    match review.evidence_adapter {
                        crate::ReviewEvidenceAdapter::GithubApproval => (
                            reader.pages(repo, &format!("pulls/{pull_request}/reviews"), None)?,
                            vec![],
                        ),
                        crate::ReviewEvidenceAdapter::GithubCheckRun => (
                            vec![],
                            reader.pages(
                                repo,
                                &format!("commits/{}/check-runs?filter=latest", intent.spec.commit),
                                Some("check_runs"),
                            )?,
                        ),
                    }
                };
                let aggregate = if review.evidence_adapter
                    == crate::ReviewEvidenceAdapter::GithubApproval
                {
                    match fixture {
                        Some(f) => f.aggregate.clone(),
                        None => {
                            let remaining =
                                reader.deadline.saturating_duration_since(Instant::now());
                            if remaining.is_zero() {
                                return Err(AcceptanceError::Unavailable);
                            }
                            let snapshot = crate::review::load_review_provider_snapshot_bounded(
                                carrier.repo.root(),
                                repo,
                                i64::try_from(*pull_request).map_err(|_| invalid("PR number"))?,
                                &review,
                                remaining,
                            )
                            .map_err(|_| AcceptanceError::Unavailable)?;
                            if snapshot.pr_number != *pull_request as i64
                                || snapshot.head_sha != intent.spec.commit
                                || snapshot.target_branch
                                    != s.base_ref.strip_prefix("refs/heads/").unwrap_or("")
                                || snapshot.state != "MERGED"
                                || snapshot.is_draft
                            {
                                return Err(invalid("aggregate review subject"));
                            }
                            snapshot.review_decision
                        }
                    }
                } else {
                    None
                };
                if !review_pass(
                    &review,
                    &intent.spec.commit,
                    str_at(&raw, "/user/login")?,
                    aggregate.as_deref(),
                    &reviews,
                    &checks,
                )? {
                    decision = ProviderDecision::MissingReview;
                }
            }
            // A provider event authorizes its source route; review-gated local
            // shipping remains a separate policy. This adapter performs no ship.
            (
                decision,
                accepted,
                Some(ObjectDigest::of(&serde_json::to_vec(&raw)?).hex()),
            )
        }
    };
    if decision != ProviderDecision::Accepted {
        return Ok((decision, None, None, digest));
    }
    let accepted = accepted.ok_or(AcceptanceError::Unavailable)?;
    if query_ref(carrier, &s.base_ref)?.as_deref() != Some(&accepted) {
        return Ok((ProviderDecision::TargetDrift, Some(accepted), None, digest));
    }
    fetch(broker, carrier, intent, &accepted)?;
    let accepted_oid = sha(&accepted)?;
    let snapshot = archive::snapshot_of_commit(carrier.repo.root(), &accepted_oid)?;
    let tree = archive::raw_commit_tree(carrier.repo.root(), &accepted_oid)?;
    let (after_config, _, _, after_mergify) = policies(carrier, &accepted)?;
    if snapshot.id().as_str() != intent.spec.source
        || tree != intent.spec.tree
        || ObjectDigest::of(&after_config).hex() != s.config_digest
        || after_mergify.as_ref().map(|b| ObjectDigest::of(b).hex()) != s.mergify_digest
    {
        return Ok((
            ProviderDecision::TargetDrift,
            Some(accepted),
            Some(tree),
            digest,
        ));
    }
    // Recheck the authoritative ref after content read; movement is an explicit
    // drift result, never a transferred approval for a newer base.
    if query_ref(carrier, &s.base_ref)?.as_deref() != Some(&accepted) {
        return Ok((
            ProviderDecision::TargetDrift,
            Some(accepted),
            Some(tree),
            digest,
        ));
    }
    Ok((
        ProviderDecision::Accepted,
        Some(accepted),
        Some(tree),
        digest,
    ))
}
