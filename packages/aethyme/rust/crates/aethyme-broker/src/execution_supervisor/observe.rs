//! Observing one command in the sandbox.

use super::*;

impl DockerExecutor {
    pub fn runtime(&self) -> &RuntimeDescription {
        &self.runtime
    }
}

/// Observations of daemon-attached streams, never candidate result files.
pub(crate) struct ObservedCommand {
    pub exit: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

pub(super) fn reconstruct_artifact_output(
    store: &CollaborationStore,
    target_revision: &RecordId,
    record: &ObjectDigest,
    dest: &Path,
    expected: &SourceSnapshot,
    max_output_bytes: u64,
) -> Result<SourceSnapshot, SupervisorError> {
    let max_output_bytes = usize::try_from(max_output_bytes).map_err(|_| SupervisorError::Limit)?;
    let limits = snapshot::RECONSTRUCTION_LIMITS.with_max_output_bytes(max_output_bytes);
    let archive_guard = crate::collaboration_gc::archive_use(store)?;
    let id = expected.id();
    let mut objects = Vec::with_capacity(expected.entries().len() + 2);
    objects.push(*record);
    objects.push(ObjectDigest::of_snapshot(&id));
    objects.extend(
        expected
            .entries()
            .iter()
            .map(|entry| ObjectDigest::from_bytes(*entry.content_sha256())),
    );
    if !target::artifact_objects_are_retained(store, target_revision, &objects, &archive_guard)? {
        return Err(SupervisorError::Tampered(
            "artifact objects are not retained by the target revision".into(),
        ));
    }
    let manifest = archive::reconstruct_artifact_bounded_under_guard(
        store,
        expected,
        dest,
        limits,
        &archive_guard,
    )?;
    if manifest != *expected {
        return Err(SupervisorError::Tampered("sealed artifact mismatch".into()));
    }
    Ok(manifest)
}

impl DockerExecutor {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn observe_cli<F, G>(
        &self,
        store: &CollaborationStore,
        execution: &ExecutionSnapshot,
        artifact: &SealedArtifact,
        generation: &str,
        arguments: &[String],
        stdin: &[u8],
        admission: crate::execution_resources::Admission<'_>,
        cancel: &AtomicBool,
        authorize: F,
    ) -> Result<ObservedCommand, SupervisorError>
    where
        F: FnMut() -> Result<G, SupervisorError>,
    {
        let spec = execution.spec();
        if spec.profile.runtime_profile != self.runtime.id()
            || docker::probe(&self.cli)? != self.runtime
        {
            return Err(SupervisorError::Unsupported("runtime/profile drift".into()));
        }
        docker::image(
            &self.cli,
            &spec.profile.verifier_image,
            &spec.profile.architecture,
        )?;
        let _archive = crate::collaboration_gc::archive_use(store)?;
        let directory = if let Some(policy) = &self.resources {
            tempfile::TempDir::new_in(&policy.temporary_root)?
        } else {
            tempfile::TempDir::new()?
        };
        let materialized = directory.path().join("artifact");
        std::fs::create_dir(&materialized)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&materialized, std::fs::Permissions::from_mode(0o755))?;
        }

        let manifest = reconstruct_artifact_output(
            store,
            execution.target_revision(),
            &artifact.record,
            &materialized,
            &artifact.output.manifest,
            spec.profile.build_limits.output_bytes,
        )?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for entry in manifest.entries() {
                let relative = std::str::from_utf8(entry.path())
                    .map_err(|_| SupervisorError::Tampered("artifact path".into()))?;
                let mut parent = std::path::Path::new(relative).parent();
                while let Some(path) = parent {
                    if path.as_os_str().is_empty() {
                        break;
                    }
                    std::fs::set_permissions(
                        materialized.join(path),
                        std::fs::Permissions::from_mode(0o755),
                    )?;
                    parent = path.parent();
                }
            }
        }
        let mut job = docker::Job::new(&self.cli, generation, admission);
        let mut authorize = authorize;
        if self.resources.is_some() {
            job.capacity(self.resource_policy()?, cancel, &mut authorize)?;
        }
        let result = job.cli_trial(
            spec,
            &materialized,
            artifact.output_id().as_str(),
            arguments,
            stdin,
            cancel,
            authorize,
        );
        job.cleanup()?;
        drop(job);
        if cancel.load(Ordering::SeqCst) {
            return Err(SupervisorError::Cancelled);
        }
        result
    }
}
