//! Running the train's gates and deciding on the outcome.

use super::*;

impl Broker {
    pub(super) fn run_train_gates(
        &mut self,
        workspace: &Path,
    ) -> Result<Vec<crate::gates::GateRunOutcome>, BrokerOpError> {
        match self.run_all_gates(workspace) {
            // Like ordinary submit, an undeclared gate policy selects no
            // checks. Invalid or untrusted policies must still refuse.
            Err(BrokerOpError::GateConfig(crate::gates::GateConfigError::Missing(_))) => {
                Ok(Vec::new())
            }
            result => result,
        }
    }

    pub(super) fn find_gate_failure_culprit(
        &mut self,
        root: &Path,
        workspace: &Path,
        train_id: &str,
        gate_run_id: &str,
        base_sha: &str,
        candidates: &[crate::store::VerifiedTrainSession],
    ) -> Result<usize, BrokerOpError> {
        let mut probe = |subset: &[crate::store::VerifiedTrainSession]| {
            set_train_revision(workspace, base_sha, subset).map_err(train_refused)?;
            if !conflict_change_ids(workspace)
                .map_err(train_refused)?
                .is_empty()
            {
                return Err(train_refused(
                    "train gate bisection encountered an unresolved conflict",
                ));
            }
            let gate_head = materialize_gate_head(workspace)?;
            let gate_started = Instant::now();
            let outcomes = match self.run_train_gates(workspace) {
                Ok(outcomes) => outcomes,
                Err(error) => {
                    self.record_train_gate_error(
                        root,
                        train_id,
                        gate_run_id,
                        base_sha,
                        gate_head.trim(),
                        subset,
                        true,
                        elapsed_ms(gate_started),
                        &error,
                    );
                    return Err(error);
                }
            };
            self.record_train_gate_events(
                root,
                train_id,
                gate_run_id,
                base_sha,
                gate_head.trim(),
                subset,
                &outcomes,
                true,
            );
            match train_gate_decision(&outcomes) {
                TrainGateDecision::Incomplete => {
                    let gates = incomplete_gate_names(&outcomes);
                    Err(train_refused(format!(
                        "train bisection gates did not produce a verdict ({gates}); no session was ejected"
                    )))
                }
                TrainGateDecision::Fail => Ok(Some(())),
                TrainGateDecision::Pass => Ok(None),
            }
        };
        // A failing baseline is not evidence against any session. An empty
        // subset has exactly the default branch's tree and gate definitions.
        if probe(&[])?.is_some() {
            return Err(train_refused(format!(
                "candidate gates also failed on the default branch tree at {base_sha}; no session was ejected"
            )));
        }
        let (culprit, ()) = isolate_train_failure(candidates, (), probe)?;
        Ok(culprit)
    }
}

pub(super) fn train_gate_is_incomplete(outcome: &crate::gates::GateRunOutcome) -> bool {
    outcome.is_host_fault()
        || !matches!(
            outcome.status,
            crate::GateStatus::Pass | crate::GateStatus::Fail
        )
}

pub(super) fn train_gate_decision(outcomes: &[crate::gates::GateRunOutcome]) -> TrainGateDecision {
    if outcomes.iter().any(train_gate_is_incomplete) {
        TrainGateDecision::Incomplete
    } else if outcomes
        .iter()
        .any(|outcome| outcome.status.as_str() == "fail")
    {
        TrainGateDecision::Fail
    } else {
        TrainGateDecision::Pass
    }
}
