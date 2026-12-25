//! Terminating the helper and verifying it.

use super::*;

impl InlineExecSupervisor {
    #[cfg(unix)]
    pub(super) fn abort_and_verify(&mut self) -> Result<(), String> {
        if let Some(control) = self.control.as_mut()
            && let Err(error) = write_frame(control, &ParentFrameRef::Abort)
        {
            crate::warn_unrecorded("send process supervisor abort", Err::<(), _>(error));
        }
        self.terminate_and_verify()
    }

    #[cfg(unix)]
    pub(super) fn terminate_and_verify(&mut self) -> Result<(), String> {
        if self.terminalized {
            return Ok(());
        }
        drop(self.control.take()); // EOF makes the helper abort any active child.
        let child = self.child.as_mut().ok_or_else(|| {
            "helper child handle disappeared before cleanup was verified".to_string()
        })?;
        let deadline = std::time::Instant::now() + HELPER_EXIT_TIMEOUT;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Ok(None) => {
                    // The helper is still our unreaped direct child, so this
                    // signal cannot target a recycled pid. Its in-group watcher
                    // performs descendant cleanup after helper exit.
                    child
                        .kill()
                        .map_err(|error| format!("could not stop owned helper: {error}"))?;
                    let reap_deadline = std::time::Instant::now() + HELPER_EXIT_TIMEOUT;
                    loop {
                        match child.try_wait() {
                            Ok(Some(_)) => break,
                            Ok(None) if std::time::Instant::now() < reap_deadline => {
                                std::thread::sleep(std::time::Duration::from_millis(10));
                            }
                            Ok(None) => {
                                return Err("owned helper did not reap after stop signal".into());
                            }
                            Err(error) => {
                                return Err(format!("could not reap owned helper: {error}"));
                            }
                        }
                    }
                    break;
                }
                Err(error) => return Err(format!("could not inspect owned helper: {error}")),
            }
        }
        wait_process_group_absent(self.process_group)?;
        if let Some(producer) = self.artifact_use.as_mut()
            && producer.is_unsettled_running()
        {
            let child = self.child.as_mut().ok_or_else(|| {
                "helper child handle disappeared before artifact-use settlement".to_string()
            })?;
            producer
                .finish_verified_quiescence(child)
                .map_err(|error| format!("could not settle artifact-use marker: {error}"))?;
        }
        drop(self.child.take());
        self.terminalized = true;
        Ok(())
    }

    #[cfg(unix)]
    pub(super) fn terminate_not_started_and_verify(&mut self) -> Result<(), String> {
        self.terminate_and_verify()?;
        if let Some(producer) = self.artifact_use.as_mut()
            && producer.is_pre_dispatch()
        {
            producer.finish_not_started().map_err(|error| {
                format!("could not clear pre-dispatch artifact-use marker: {error}")
            })?;
        }
        Ok(())
    }
}
