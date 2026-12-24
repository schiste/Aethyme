//! The envelope, snapshot and gaps of an answer.

use super::*;

impl ViewReader {
    pub(super) fn envelope(
        &self,
        operation: Operation,
        subject: Subject,
        base_subject: Option<Subject>,
        answer: Answer,
    ) -> AnalysisEnvelope {
        let Answer {
            complete,
            truncated,
            gaps,
            result,
        } = answer;
        let provenance = vec![
            ("view", text(&self.manifest.view)),
            ("generation", int(self.manifest.generation)),
            (
                "fragment_set_sha256",
                text(&self.manifest.fragment_set_sha256),
            ),
            ("mode", text("fresh")),
        ];
        AnalysisEnvelope {
            operation,
            subject,
            base_subject,
            profile: self.manifest.profile.reference(),
            outcome: Outcome::Available,
            // Facts were computed from the exact retained bytes.
            freshness: Freshness::Exact,
            coverage: if complete {
                Coverage::CompleteWithinProfile
            } else {
                Coverage::Partial
            },
            limits: if truncated {
                Limits::Truncated
            } else {
                Limits::WithinLimits
            },
            reason: None,
            gaps,
            heuristic_confidence: None,
            provenance: Some(object(provenance)),
            limit_detail: None,
            result: Some(result),
        }
    }

    pub(super) fn snapshot(&self) -> Result<SourceSnapshotId, ViewError> {
        SourceSnapshotId::parse(&self.manifest.snapshot).map_err(|error| ViewError::Corrupt {
            view: self.manifest.view.clone(),
            detail: error.to_string(),
        })
    }

    pub(super) fn view_gaps(&self) -> Vec<String> {
        let mut gaps: Vec<String> = self
            .manifest
            .coverage_gaps
            .iter()
            .map(|gap| format!("coverage:{gap}"))
            .collect();
        if self.manifest.state == ViewState::Partial {
            gaps.push("view_partial".into());
        }
        gaps
    }
}
