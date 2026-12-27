//! Recovery errors and path components.

use super::*;

pub(super) fn recovery_error(progress: RecoveryProgress, source: io::Error) -> RecoveryError {
    RecoveryError { source, progress }
}

pub(super) fn deadline_error() -> io::Error {
    io::Error::new(
        io::ErrorKind::TimedOut,
        "preparation-cache rotation recovery deadline elapsed",
    )
}

pub(super) fn component(name: &str) -> io::Result<CString> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\\') {
        return Err(invalid_record("rotation path is not one component"));
    }
    CString::new(name).map_err(|_| invalid_record("rotation path contains NUL"))
}

pub(super) fn invalid_record(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_owned())
}
