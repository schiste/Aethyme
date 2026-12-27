//! Whether a session has scratch, and the instruction to use it.

use super::*;

/// The instruction shown with an available scratch directory.
#[cfg(test)]
pub(crate) fn scratch_instruction() -> &'static str {
    SCRATCH_INSTRUCTION
}

impl SessionScratch {
    pub(super) fn available(path: PathBuf) -> Self {
        Self {
            path: Some(path),
            note: SCRATCH_INSTRUCTION.to_string(),
        }
    }

    pub(super) fn unavailable(reason: impl Into<String>) -> Self {
        crate::phase_telemetry::add("session_scratch_unavailable", Duration::ZERO);
        Self {
            path: None,
            note: reason.into(),
        }
    }
}
