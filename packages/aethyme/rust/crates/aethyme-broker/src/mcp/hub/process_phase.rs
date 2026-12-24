use super::*;

// Process lifetime is separate from the protocol handshake (Init).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ProcessPhase {
    Starting,
    Running(Instant),
    Backoff,
    Stopped,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ProcessEvent {
    Installed(Instant),
    Exited,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct InvalidStateTransition {
    pub(super) from: ProcessPhase,
    pub(super) event: ProcessEvent,
}

impl ProcessPhase {
    pub(super) fn apply(&mut self, event: ProcessEvent) -> Result<(), InvalidStateTransition> {
        *self = match (*self, event) {
            (Self::Starting | Self::Backoff, ProcessEvent::Installed(at)) => Self::Running(at),
            (Self::Running(_), ProcessEvent::Exited) => Self::Backoff,
            (from, event) => return Err(InvalidStateTransition { from, event }),
        };
        Ok(())
    }

    // Shutdown is idempotent and can interrupt any phase, including spawn.
    pub(super) fn stop(&mut self) {
        *self = Self::Stopped;
    }

    pub(super) fn stopped(self) -> bool {
        self == Self::Stopped
    }
}
