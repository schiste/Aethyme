//! Asking launchd about the service.

use super::*;

#[cfg(target_os = "macos")]
pub(super) fn label_state(uid: u32, label: &str) -> LabelState {
    crate::scheduled_service::launchd::label_state(uid, label).unwrap_or(LabelState::Unknown)
}

#[cfg(not(target_os = "macos"))]
pub(super) fn label_state(_uid: u32, _label: &str) -> LabelState {
    LabelState::Unknown
}

#[cfg(target_os = "macos")]
pub(super) fn launchctl(args: &[String]) -> io::Result<Observation> {
    crate::scheduled_service::launchd::launchctl(args)
}

#[cfg(not(target_os = "macos"))]
pub(super) fn launchctl(_args: &[String]) -> io::Result<Observation> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "launchd services exist only on macOS",
    ))
}
