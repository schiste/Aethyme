//! Constructing and starting a supervisor.

use super::*;

impl InlineExecSupervisor {
    pub(crate) fn with_observation(
        self,
        target: Option<crate::store::guarded_exec::HelperObservationTarget>,
    ) -> Self {
        #[cfg(unix)]
        {
            let mut supervisor = self;
            supervisor.observation = target;
            supervisor
        }
        #[cfg(not(unix))]
        {
            std::mem::drop(target);
            self
        }
    }

    pub(crate) fn with_artifact_use(
        self,
        producer: Option<crate::file_lock::artifact_use::ArtifactUseProducer>,
    ) -> Self {
        #[cfg(unix)]
        {
            let mut supervisor = self;
            supervisor.artifact_use = producer;
            supervisor
        }
        #[cfg(not(unix))]
        {
            std::mem::drop(producer);
            self
        }
    }

    #[cfg(unix)]
    pub(crate) fn start(executable: &Path) -> Result<Self, InlineExecError> {
        Self::start_with_stdin(
            executable,
            std::process::Stdio::null(),
            std::process::Stdio::inherit(),
            false,
            false,
        )
    }

    #[cfg(unix)]
    pub(crate) fn start_inheriting_stdin(
        executable: &Path,
        stdout: std::process::Stdio,
    ) -> Result<Self, InlineExecError> {
        Self::start_with_stdin(
            executable,
            std::process::Stdio::inherit(),
            stdout,
            false,
            false,
        )
    }
}
