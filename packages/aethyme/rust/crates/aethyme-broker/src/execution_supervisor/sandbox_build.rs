//! The sandboxed build itself.

use super::*;

impl DockerExecutor {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_inner(
        &self,
        store: &mut CollaborationStore,
        owner: &ControllerOwner,
        execution: &ExecutionSnapshot,
        cancel: &AtomicBool,
        generation: String,
        admission: crate::execution_resources::Admission<'_>,
        attempt: Option<&crate::local_budget::Attempt>,
    ) -> Result<BuildObservation, SupervisorError> {
        active(store, owner, execution)?;
        let spec = execution.spec();
        // First profile performs only raw materialization. Prepared output is
        // data until an independently selected preparation recipe is observed.
        if spec.preparation.is_some() {
            return Err(SupervisorError::Unsupported(
                "unwitnessed preparation".into(),
            ));
        }
        if spec.profile.runtime_profile != self.runtime.id()
            || spec.profile.architecture != self.runtime.architecture
            || docker::probe(&self.cli)? != self.runtime
        {
            return Err(SupervisorError::Unsupported("runtime/profile drift".into()));
        }
        docker::image(
            &self.cli,
            &spec.profile.build_image,
            &spec.profile.architecture,
        )?;
        let inputs = snapshot::materialize_in(
            store,
            owner,
            execution,
            self.resources.as_ref().map(|p| p.temporary_root.as_path()),
        )?;
        let mut job = docker::Job::new(&self.cli, &generation, admission);
        let mut authorize = || {
            let authority = active(store, owner, execution)?;
            let budget = if let Some(attempt) = attempt {
                Some(crate::local_budget::execution_guard(
                    store,
                    owner,
                    attempt,
                    execution,
                    crate::execution_resources::build_envelope(execution)?.units()?,
                )?)
            } else {
                None
            };
            Ok((authority, budget))
        };
        if self.resources.is_some() {
            job.capacity(self.resource_policy()?, cancel, &mut authorize)?;
        }
        let result = job.build(&inputs, cancel, &mut authorize);
        // Teardown must succeed; cancellation latched during export/cleanup
        // invalidates the result before a capability can be constructed.
        job.cleanup()?;
        drop(job);
        let result = if cancel.load(Ordering::SeqCst) {
            Err(SupervisorError::Cancelled)
        } else {
            result
        };
        let detail = result.as_ref().err().map(ToString::to_string);
        let (outcome, exit, output) = match result {
            Ok((exit, output)) if exit == 0 => (Outcome::Built, Some(exit), Some(output)),
            Ok((exit, _)) => (Outcome::CodeFailed, Some(exit), None),
            Err(SupervisorError::Cancelled) => (Outcome::Cancelled, None, None),
            Err(SupervisorError::TimedOut) => (Outcome::TimedOut, None, None),
            Err(SupervisorError::Tampered(_)) => (Outcome::TamperingDetected, None, None),
            Err(SupervisorError::Inconclusive(_)) => (Outcome::Inconclusive, None, None),
            Err(SupervisorError::Infrastructure(_) | SupervisorError::Limit) => {
                (Outcome::InfrastructureDeferred, None, None)
            }
            Err(error) => return Err(error),
        };
        let artifact = if let Some(output) = output {
            let archive_guard = crate::collaboration_gc::archive_use(store)?;
            let response_guard = crate::collaboration_sensitive::response_use(store)?;
            let authority_guard = target::authorize(store, owner)?;
            let retention = target::ArtifactRetentionPermit::new(
                store,
                owner,
                &archive_guard,
                &response_guard,
                &authority_guard,
            )?;
            require_active(store, owner, execution, &authority_guard)?;
            let packaging = format!(
                "sha256:{}",
                ObjectDigest::of(&serde_json::to_vec(&spec.build)?).hex()
            );
            let record=Record::decode(&serde_json::to_vec(&serde_json::json!({"schema":ARTIFACT_SCHEMA,"execution":execution.id().as_str(),"target_revision":execution.target_revision().as_str(),"output":output.manifest.id().as_str(),"packaging":packaging,"runtime":self.runtime.id(),"generation":generation}))?,&[&SCHEMA]).map_err(|e|SupervisorError::Tampered(e.to_string()))?;
            let mut objects = Vec::new();
            for bytes in output.files.values() {
                objects.push(archive::put_object(store, bytes)?);
            }
            objects.push(archive::put_object(
                store,
                &output.manifest.manifest_bytes(),
            )?);
            let physical = archive::put_object(store, &record.canonical_bytes())?;
            objects.push(physical);
            target::retain_artifacts_under_guards(
                store,
                execution.target_revision(),
                &[],
                &objects,
                &retention,
            )?;
            if cancel.load(Ordering::SeqCst) {
                return Ok(BuildObservation {
                    outcome: Outcome::Cancelled,
                    artifact: None,
                    generation,
                    exit: None,
                    detail: Some("cancelled before sealing".into()),
                });
            }
            Some(SealedArtifact {
                id: record.id(),
                record: physical,
                output,
                execution: execution.id().clone(),
                generation: generation.clone(),
                runtime: self.runtime.id(),
                epoch: owner.authority_epoch().clone(),
            })
        } else {
            None
        };
        Ok(BuildObservation {
            outcome,
            detail,
            artifact,
            generation,
            exit,
        })
    }
}
