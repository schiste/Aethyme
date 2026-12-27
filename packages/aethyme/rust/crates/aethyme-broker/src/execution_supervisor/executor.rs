//! Configuring a Docker executor.

use super::*;

impl DockerExecutor {
    pub fn with_resources(
        mut self,
        policy: crate::execution_resources::ResourcePolicy,
    ) -> Result<Self, SupervisorError> {
        if policy.runtime != self.runtime.id() || policy.daemon != self.runtime.daemon_id {
            return Err(SupervisorError::Unsupported(
                "resource policy/runtime mismatch".into(),
            ));
        }
        docker::image(&self.cli, &policy.meter_image, &self.runtime.architecture)?;
        self.resources = Some(policy);
        Ok(self)
    }

    pub(crate) fn optional_temporary_root(&self) -> Option<&Path> {
        self.resources.as_ref().map(|p| p.temporary_root.as_path())
    }

    pub(crate) fn endpoint(&self) -> &str {
        &self.cli.endpoint
    }

    pub(crate) fn resource_policy(
        &self,
    ) -> Result<&crate::execution_resources::ResourcePolicy, SupervisorError> {
        self.resources.as_ref().ok_or_else(|| {
            SupervisorError::Infrastructure("explicit host resource policy required".into())
        })
    }
}
