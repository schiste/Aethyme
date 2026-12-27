//! Settling artifact use at dispatch.

use super::*;

impl GateArtifactUseGuard {
    pub(super) fn finish_not_started(&mut self) -> std::io::Result<()> {
        let Some(producer) = self.producer.as_mut() else {
            return Ok(());
        };
        if !producer.is_pre_dispatch() {
            return Ok(());
        }
        if !self.no_spawn_proven {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "gate producer may have dispatched a checkout writer; retain its marker",
            ));
        }
        producer.finish_not_started()
    }

    pub(super) fn dispatch_attempted(&mut self) {
        self.no_spawn_proven = false;
    }

    pub(super) fn confirm_no_spawn_or_quiescence(&mut self) {
        self.no_spawn_proven = true;
    }
}
