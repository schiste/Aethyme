//! What a build observed.

use super::*;

#[derive(Debug)]
pub struct BuildObservation {
    pub(super) outcome: Outcome,
    pub(super) artifact: Option<SealedArtifact>,
    pub(super) generation: String,
    pub(super) exit: Option<i32>,
    pub(super) detail: Option<String>,
}

impl BuildObservation {
    pub fn outcome(&self) -> Outcome {
        self.outcome
    }

    pub fn artifact(&self) -> Option<&SealedArtifact> {
        self.artifact.as_ref()
    }

    pub fn into_artifact(self) -> Option<SealedArtifact> {
        self.artifact
    }

    pub fn generation(&self) -> &str {
        &self.generation
    }
}
