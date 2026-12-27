//! Classifying integration commits without an operator.

use super::*;

pub(super) fn classify_automatic_entries(
    repo: &crate::git::GitRepo,
    candidates: &[Candidate],
    upstream_head: &str,
) -> Result<Vec<Option<IntegrationReconcileEntry>>, BrokerOpError> {
    // Without a deadline the classification always completes.
    Ok(
        classify_automatic_entries_within(repo, candidates, upstream_head, None)?
            .unwrap_or_default(),
    )
}

/// [`classify_automatic_entries`], giving up with `None` once `deadline`
/// passes. Reporting surfaces pass one; reconciliation itself never does,
/// because a partial classification must not drive a ref change.
pub(super) fn classify_automatic_entries_within(
    repo: &crate::git::GitRepo,
    candidates: &[Candidate],
    upstream_head: &str,
    deadline: Option<std::time::Instant>,
) -> Result<Option<Vec<Option<IntegrationReconcileEntry>>>, BrokerOpError> {
    let expired = || deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline);
    let mut classified: Vec<Option<IntegrationReconcileEntry>> = vec![None; candidates.len()];

    // Integration reconcile asks whether each exact session HEAD is present
    // on the selected upstream. Finish and cleanup use their configured local
    // delivery targets; cleanup also has a separate remote-branch durability
    // fallback for retention. Those scopes can differ intentionally. Whenever
    // these surfaces compare the same Git target, they use this shared proof.
    for (index, candidate) in candidates.iter().enumerate() {
        if expired() {
            return Ok(None);
        }
        let verdict = match crate::representation::work_landed_within(
            repo,
            &candidate.entry.head_commit,
            upstream_head,
            deadline,
        ) {
            Ok(verdict) => verdict,
            Err(BrokerOpError::RepresentationUnavailable { reason })
                if reason.contains("time budget") =>
            {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let crate::LandingVerdict::Landed {
            evidence: landing_evidence,
            landed_by,
        } = verdict
        else {
            continue;
        };

        // The shared proof distinguishes a contribution that the target
        // already held at the common base from one carried by a later commit.
        // Do not infer landing from only the promotion's touched paths: finish
        // and cleanup require the session head's complete net content too.
        let superseded = landing_evidence == crate::LandingEvidence::NoNetChange;
        let classification = if superseded {
            IntegrationReconcileClassification::SupersededUpstream
        } else {
            IntegrationReconcileClassification::AlreadyLanded
        };
        let upstream_landing = landed_by.clone().or_else(|| {
            (landing_evidence == crate::LandingEvidence::Ancestry)
                .then(|| candidate.entry.head_commit.clone())
        });
        let evidence = if superseded {
            "upstream already held the session net content at the common base".into()
        } else if repo.is_ancestor(&candidate.merge_commit, upstream_head) {
            "promoted merge commit is reachable from upstream".into()
        } else {
            match landing_evidence {
                crate::LandingEvidence::Ancestry => {
                    "submitted session head is reachable from upstream".into()
                }
                evidence => format!(
                    "shared {} landing proof{}",
                    evidence.as_str(),
                    landed_by
                        .as_deref()
                        .map(|commit| format!(" found at {commit}"))
                        .unwrap_or_default()
                ),
            }
        };
        classified[index] = Some(entry_report(
            candidate,
            classification,
            upstream_landing,
            None,
            Vec::new(),
            evidence,
        ));
    }

    Ok(Some(classified))
}

pub(super) fn entry_report(
    candidate: &Candidate,
    classification: IntegrationReconcileClassification,
    upstream_landing: Option<String>,
    replayed_commit: Option<String>,
    conflicts: Vec<String>,
    evidence: String,
) -> IntegrationReconcileEntry {
    IntegrationReconcileEntry {
        queue_entry_id: candidate.entry.id,
        session_id: candidate.entry.session_id,
        classification,
        old_merge_commit: candidate.merge_commit.clone(),
        upstream_landing,
        replayed_commit,
        files: candidate.files.clone(),
        conflicts,
        evidence,
        operator_resolution: None,
    }
}
