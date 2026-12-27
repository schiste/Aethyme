//! The frames between the supervisor and its helper.

use super::*;

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) enum ParentFrame {
    Run {
        cwd: PathBuf,
        command: Vec<String>,
        environment: Vec<(String, String)>,
        observation: Option<crate::store::guarded_exec::HelperObservationTarget>,
    },
    Ping,
    Abort,
}

#[derive(serde::Serialize)]
pub(super) enum ParentFrameRef<'a> {
    Run {
        cwd: &'a Path,
        command: &'a [String],
        environment: &'a [(String, String)],
        observation: Option<&'a crate::store::guarded_exec::HelperObservationTarget>,
    },
    Ping,
    Abort,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) enum HelperFrame {
    Ready,
    Started,
    Exited { code: Option<i32> },
    Aborted,
    CommandStartFailed { error: WireCommandStartError },
    Failed { reason: String },
    ExecutionUnknown { reason: String },
}

// Keep these tags independent of Rust's Debug formatting. If an ErrorKind
// has no stable wire tag, encode its name explicitly so the receiver can
// preserve a diagnostic while mapping it conservatively when no OS code exists.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum WireIoErrorKind {
    NotFound,
    PermissionDenied,
    ConnectionRefused,
    ConnectionReset,
    HostUnreachable,
    NetworkUnreachable,
    ConnectionAborted,
    NotConnected,
    AddrInUse,
    AddrNotAvailable,
    NetworkDown,
    BrokenPipe,
    AlreadyExists,
    WouldBlock,
    NotADirectory,
    IsADirectory,
    DirectoryNotEmpty,
    ReadOnlyFilesystem,
    StaleNetworkFileHandle,
    InvalidInput,
    InvalidData,
    TimedOut,
    WriteZero,
    StorageFull,
    NotSeekable,
    QuotaExceeded,
    FileTooLarge,
    ResourceBusy,
    ExecutableFileBusy,
    Deadlock,
    CrossesDevices,
    TooManyLinks,
    InvalidFilename,
    ArgumentListTooLong,
    Interrupted,
    Unsupported,
    UnexpectedEof,
    OutOfMemory,
    Other,
    Unknown { debug_name: String },
}

impl WireIoErrorKind {
    pub(super) fn from_io(kind: io::ErrorKind) -> Self {
        use io::ErrorKind as K;

        match kind {
            K::NotFound => Self::NotFound,
            K::PermissionDenied => Self::PermissionDenied,
            K::ConnectionRefused => Self::ConnectionRefused,
            K::ConnectionReset => Self::ConnectionReset,
            K::HostUnreachable => Self::HostUnreachable,
            K::NetworkUnreachable => Self::NetworkUnreachable,
            K::ConnectionAborted => Self::ConnectionAborted,
            K::NotConnected => Self::NotConnected,
            K::AddrInUse => Self::AddrInUse,
            K::AddrNotAvailable => Self::AddrNotAvailable,
            K::NetworkDown => Self::NetworkDown,
            K::BrokenPipe => Self::BrokenPipe,
            K::AlreadyExists => Self::AlreadyExists,
            K::WouldBlock => Self::WouldBlock,
            K::NotADirectory => Self::NotADirectory,
            K::IsADirectory => Self::IsADirectory,
            K::DirectoryNotEmpty => Self::DirectoryNotEmpty,
            K::ReadOnlyFilesystem => Self::ReadOnlyFilesystem,
            K::StaleNetworkFileHandle => Self::StaleNetworkFileHandle,
            K::InvalidInput => Self::InvalidInput,
            K::InvalidData => Self::InvalidData,
            K::TimedOut => Self::TimedOut,
            K::WriteZero => Self::WriteZero,
            K::StorageFull => Self::StorageFull,
            K::NotSeekable => Self::NotSeekable,
            K::QuotaExceeded => Self::QuotaExceeded,
            K::FileTooLarge => Self::FileTooLarge,
            K::ResourceBusy => Self::ResourceBusy,
            K::ExecutableFileBusy => Self::ExecutableFileBusy,
            K::Deadlock => Self::Deadlock,
            K::CrossesDevices => Self::CrossesDevices,
            K::TooManyLinks => Self::TooManyLinks,
            K::InvalidFilename => Self::InvalidFilename,
            K::ArgumentListTooLong => Self::ArgumentListTooLong,
            K::Interrupted => Self::Interrupted,
            K::Unsupported => Self::Unsupported,
            K::UnexpectedEof => Self::UnexpectedEof,
            K::OutOfMemory => Self::OutOfMemory,
            K::Other => Self::Other,
            other => Self::Unknown {
                debug_name: format!("{other:?}"),
            },
        }
    }

    pub(super) fn as_io_kind(&self) -> Option<io::ErrorKind> {
        use io::ErrorKind as K;

        Some(match self {
            Self::NotFound => K::NotFound,
            Self::PermissionDenied => K::PermissionDenied,
            Self::ConnectionRefused => K::ConnectionRefused,
            Self::ConnectionReset => K::ConnectionReset,
            Self::HostUnreachable => K::HostUnreachable,
            Self::NetworkUnreachable => K::NetworkUnreachable,
            Self::ConnectionAborted => K::ConnectionAborted,
            Self::NotConnected => K::NotConnected,
            Self::AddrInUse => K::AddrInUse,
            Self::AddrNotAvailable => K::AddrNotAvailable,
            Self::NetworkDown => K::NetworkDown,
            Self::BrokenPipe => K::BrokenPipe,
            Self::AlreadyExists => K::AlreadyExists,
            Self::WouldBlock => K::WouldBlock,
            Self::NotADirectory => K::NotADirectory,
            Self::IsADirectory => K::IsADirectory,
            Self::DirectoryNotEmpty => K::DirectoryNotEmpty,
            Self::ReadOnlyFilesystem => K::ReadOnlyFilesystem,
            Self::StaleNetworkFileHandle => K::StaleNetworkFileHandle,
            Self::InvalidInput => K::InvalidInput,
            Self::InvalidData => K::InvalidData,
            Self::TimedOut => K::TimedOut,
            Self::WriteZero => K::WriteZero,
            Self::StorageFull => K::StorageFull,
            Self::NotSeekable => K::NotSeekable,
            Self::QuotaExceeded => K::QuotaExceeded,
            Self::FileTooLarge => K::FileTooLarge,
            Self::ResourceBusy => K::ResourceBusy,
            Self::ExecutableFileBusy => K::ExecutableFileBusy,
            Self::Deadlock => K::Deadlock,
            Self::CrossesDevices => K::CrossesDevices,
            Self::TooManyLinks => K::TooManyLinks,
            Self::InvalidFilename => K::InvalidFilename,
            Self::ArgumentListTooLong => K::ArgumentListTooLong,
            Self::Interrupted => K::Interrupted,
            Self::Unsupported => K::Unsupported,
            Self::UnexpectedEof => K::UnexpectedEof,
            Self::OutOfMemory => K::OutOfMemory,
            Self::Other => K::Other,
            Self::Unknown { .. } => return None,
        })
    }
}
