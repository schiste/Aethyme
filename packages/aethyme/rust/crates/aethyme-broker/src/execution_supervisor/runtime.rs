//! Describing and probing the Docker runtime.

use super::*;

impl RuntimeDescription {
    pub fn id(&self) -> String {
        format!(
            "sha256:{}",
            ObjectDigest::of(&serde_json::to_vec(self).expect("runtime serialization")).hex()
        )
    }
}

impl DockerExecutor {
    /// Capture a runtime descriptor for operator approval and the frozen spec.
    /// Every build probes again; this does not silently follow runtime changes.
    pub fn probe(cli: PathBuf) -> Result<Self, SupervisorError> {
        if !cli.is_absolute() {
            return Err(SupervisorError::Unsupported(
                "absolute Docker CLI required".into(),
            ));
        }
        let cli = docker::Connection::local(cli)?;
        let runtime = docker::probe(&cli)?;
        Ok(Self {
            cli,
            runtime,
            resources: None,
        })
    }

    /// Capture a runtime descriptor from one operator-pinned Unix endpoint.
    /// Unlike [`Self::probe`], this path never consults `DOCKER_HOST` or a CLI
    /// context, and the endpoint remains part of the observed runtime identity.
    pub fn probe_at(cli: PathBuf, endpoint: &str) -> Result<Self, SupervisorError> {
        if !cli.is_absolute() {
            return Err(SupervisorError::Unsupported(
                "absolute Docker CLI required".into(),
            ));
        }
        let cli = docker::Connection::pinned(cli, endpoint)?;
        let runtime = docker::probe(&cli)?;
        Ok(Self {
            cli,
            runtime,
            resources: None,
        })
    }

    /// Reclaim only the named journal's exact resources after its reader lock
    /// is available. Unacknowledged creation stays held for explicit review.
    pub fn recover_resources(&self, run: &str) -> Result<(), SupervisorError> {
        let policy = self.resource_policy()?;
        if docker::probe(&self.cli)? != self.runtime {
            return Err(SupervisorError::Unsupported(
                "recovery runtime drift".into(),
            ));
        }
        let mut run = crate::execution_resources::Run::recover(policy, run)?;
        docker::recover(&self.cli, &mut run)
    }
}
