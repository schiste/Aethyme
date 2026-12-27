//! Verifying a sealed artifact's record.

use super::*;

impl SealedArtifact {
    pub fn generation(&self) -> &str {
        &self.generation
    }

    pub fn runtime(&self) -> &str {
        &self.runtime
    }

    pub(crate) fn verify_record(
        &self,
        store: &CollaborationStore,
        execution: &ExecutionSnapshot,
    ) -> Result<(), SupervisorError> {
        let packaging = format!(
            "sha256:{}",
            ObjectDigest::of(&serde_json::to_vec(&execution.spec().build)?).hex()
        );
        let record=Record::decode(&serde_json::to_vec(&serde_json::json!({"schema":ARTIFACT_SCHEMA,"execution":execution.id().as_str(),"target_revision":execution.target_revision().as_str(),"output":self.output_id().as_str(),"packaging":packaging,"runtime":self.runtime,"generation":self.generation}))?,&[&SCHEMA]).map_err(|e|SupervisorError::Tampered(e.to_string()))?;
        if record.id() != self.id
            || archive::read_object(store, &self.record)? != record.canonical_bytes()
        {
            return Err(SupervisorError::Tampered("artifact record mismatch".into()));
        }
        Ok(())
    }

    pub fn authority_epoch(&self) -> &crate::local_authority::Epoch {
        &self.epoch
    }
}
