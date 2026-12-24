//! Command start errors and results on the wire.

use super::*;

#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WireCommandStartError {
    pub(super) kind: WireIoErrorKind,
    pub(super) raw_os_error: Option<i32>,
    pub(super) message: String,
}

impl WireCommandStartError {
    pub(super) fn capture(error: io::Error) -> Self {
        Self {
            kind: WireIoErrorKind::from_io(error.kind()),
            raw_os_error: error.raw_os_error(),
            message: error.to_string(),
        }
    }

    pub(super) fn into_io_error(self) -> io::Result<io::Error> {
        if let Some(raw_os_error) = self.raw_os_error {
            let error = io::Error::from_raw_os_error(raw_os_error);
            if let Some(expected_kind) = self.kind.as_io_kind()
                && error.kind() != expected_kind
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "helper spawn error kind {:?} disagrees with raw OS error {raw_os_error} ({:?})",
                        expected_kind,
                        error.kind()
                    ),
                ));
            }
            if let WireIoErrorKind::Unknown { debug_name } = self.kind {
                crate::warn_unrecorded(
                    "preserve raw spawn error with unknown remote io::ErrorKind",
                    Err::<(), _>(io::Error::other(format!(
                        "unmapped remote io::ErrorKind {debug_name}; raw OS error {raw_os_error}"
                    ))),
                );
            }
            return Ok(error);
        }

        match self.kind {
            WireIoErrorKind::Unknown { debug_name } => Ok(io::Error::other(format!(
                "unmapped remote std::io::ErrorKind {debug_name}: {}",
                self.message
            ))),
            kind => match kind.as_io_kind() {
                Some(kind) => Ok(io::Error::new(kind, self.message)),
                None => Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "known wire io::ErrorKind did not map to std::io::ErrorKind",
                )),
            },
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct CommandResult {
    pub exit_code: Option<i32>,
    pub succeeded: bool,
    pub termination: CommandTermination,
    pub command_started: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommandTermination {
    Exited,
    TimedOut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommandDispatchState {
    Started,
    NotStarted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GenericExecMode {
    Supervised,
    Legacy(String),
}
