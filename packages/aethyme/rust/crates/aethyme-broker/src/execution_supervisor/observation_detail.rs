//! Detail of a build observation, and its test witness.

use super::*;

impl BuildObservation {
    pub fn detail(&self) -> Option<&str> {
        self.detail.as_deref()
    }

    pub fn exit_code(&self) -> Option<i32> {
        self.exit
    }
}

#[cfg(test)]
#[derive(Debug)]
pub(crate) struct BuildObservationWitness {
    pub(crate) kind: BuildObservationWitnessKind,
    pub(crate) run_id: String,
    pub(crate) outcome: Option<Outcome>,
    pub(crate) exit_code: Option<i32>,
    pub(crate) detail: Option<String>,
    pub(crate) artifact_present: bool,
}

#[cfg(test)]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum BuildObservationWitnessKind {
    Observation,
    Error,
}

#[cfg(test)]
impl BuildObservationWitness {
    pub(super) fn capture(
        result: &Result<BuildObservation, SupervisorError>,
        run_id: &str,
    ) -> Self {
        let bounded = |text: &str| text.chars().take(512).collect();
        match result {
            Ok(observation) => Self {
                kind: BuildObservationWitnessKind::Observation,
                run_id: run_id.to_owned(),
                outcome: Some(observation.outcome()),
                exit_code: observation.exit_code(),
                detail: observation.detail().map(bounded),
                artifact_present: observation.artifact().is_some(),
            },
            Err(error) => Self {
                kind: BuildObservationWitnessKind::Error,
                run_id: run_id.to_owned(),
                outcome: None,
                exit_code: None,
                detail: Some(bounded(&error.to_string())),
                artifact_present: false,
            },
        }
    }
}
