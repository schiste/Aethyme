//! The entry points of the safety check and the rescue assessment.

use super::*;

impl crate::Broker {
    /// Whether `session` may close before its class window: `Ok` only when
    /// every check of the rule holds now (see the module documentation).
    pub(crate) fn abandonment_safety_check(
        &self,
        session: &crate::Session,
    ) -> Result<(), UnsafeReason> {
        let _span = crate::phase_telemetry::span("abandonment_safety_check");
        #[cfg(test)]
        let forced_failure = FAIL_NEXT_LOOKS.with(|remaining| {
            let left = remaining.get();
            remaining.set(left.saturating_sub(1));
            left > 0
        });
        #[cfg(not(test))]
        let forced_failure = false;
        let verdict = if forced_failure {
            Err(UnsafeReason::Untracked)
        } else {
            self.abandonment_safety_verdict(session)
        };
        crate::phase_telemetry::add(
            match verdict {
                Ok(()) => "abandonment_safety_safe",
                Err(_) => "abandonment_safety_unsafe",
            },
            Duration::ZERO,
        );
        verdict
    }

    fn abandonment_safety_verdict(&self, session: &crate::Session) -> Result<(), UnsafeReason> {
        self.abandonment_safety_verdict_deferring(session, None)
    }

    /// What the rescue needs to know about `session`: the tips no safe place
    /// holds, and whether anything else (a stash, an operation in progress,
    /// a staged or unstaged change, an untracked file) is on the session.
    /// Every check of the rule runs, so a tip that is not contained does not
    /// hide a dirty tree; the answer is evaluated now, never remembered.
    pub(crate) fn rescue_assessment(&self, session: &crate::Session) -> RescueAssessment {
        let _span = crate::phase_telemetry::span("session_rescue_assess");
        let mut findings = TipFindings::default();
        match self.abandonment_safety_verdict_deferring(session, Some(&mut findings)) {
            Err(
                UnsafeReason::InProgress
                | UnsafeReason::Stash
                | UnsafeReason::Staged
                | UnsafeReason::Unstaged
                | UnsafeReason::Untracked,
            ) => RescueAssessment::Uncommitted,
            Err(_) => RescueAssessment::NotExamined,
            Ok(()) => match (findings.head, findings.branch) {
                (None, None) => RescueAssessment::NothingToRescue,
                (Some(head), None) => RescueAssessment::Commit(head),
                (None, Some(branch)) => RescueAssessment::Commit(branch),
                (Some(head), Some(branch)) if head == branch => RescueAssessment::Commit(head),
                (Some(head), Some(branch)) => {
                    // One rescue ref names one commit: the branch tip may
                    // stay out only when HEAD already holds it.
                    match self.repo_handle().is_ancestor_checked(&branch, &head) {
                        Ok(true) => RescueAssessment::Commit(head),
                        Ok(false) => RescueAssessment::MultipleTips,
                        Err(_) => RescueAssessment::NotExamined,
                    }
                }
            },
        }
    }
}
