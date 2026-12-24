//! Errors of preparation.

use super::*;

#[derive(Debug, thiserror::Error)]
pub enum PreparationError {
    #[error("preparation configuration at {path} is invalid: {reason}")]
    InvalidConfig { path: String, reason: String },
    #[error("preparation input {path:?} is missing or is not a regular file")]
    InvalidInput { path: String },
    #[error(
        "preparation output {path:?} is a symlink; cross-worktree dependency links are forbidden"
    )]
    SymlinkOutput { path: String },
    #[error("managed preparation storage path {path:?} contains a symlink component")]
    ManagedStorageSymlink { path: PathBuf },
    #[error(
        "managed preparation storage declares {paths} path(s) across {steps} step(s), but reservation and root adoption are not wired yet; no preparation command was started. Retry after managed-storage enforcement is available"
    )]
    ManagedStorageNotReady { paths: usize, steps: usize },
    #[error(
        "runtime executable for {name:?} is unavailable; install the declared tool, then retry `aethyme broker submit prepare --session {session_id}`"
    )]
    RuntimeProbe { name: String, session_id: i64 },
    #[error(
        "offline preparation requires step {step:?}, but it has no offline_command and the prepared state is not current"
    )]
    OfflineUnavailable { step: String },
    #[error(
        "preparation step {step:?} failed with exit {exit_code:?}; inspect its output{output_log}, then retry `aethyme broker submit prepare --session {session_id}`"
    )]
    StepFailed {
        step: String,
        exit_code: Option<i32>,
        session_id: i64,
        /// ` (last lines: <path>)` naming the step output log, or empty.
        output_log: String,
    },
    #[error(
        "preparation command supervision is unavailable: {reason}; no repository command was started"
    )]
    SupervisorUnavailable { reason: String },
    #[error(
        "preparation command result for session {session_id} could not be confirmed after dispatch: {reason}; process cleanup was verified, but command effects may have occurred. Inspect the worktree before retrying"
    )]
    CommandOutcomeUnknown { session_id: i64, reason: String },
    #[error(
        "preparation for session {session_id} could not verify process cleanup: {reason}; its state remains in progress and any shared-cache lease was not released"
    )]
    CleanupUnknown { session_id: i64, reason: String },
    #[error(
        "preparation for session {session_id} is already in progress or has unresolved cleanup; inspect its preparation status and host lease before retrying"
    )]
    PriorPreparationIncomplete { session_id: i64 },
    #[error(
        "preparation step {step:?} did not produce declared outputs: {paths}; retry after fixing the repository command"
    )]
    MissingOutputs { step: String, paths: String },
    #[error("preparation state i/o at {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("preparation state at {path} is invalid: {reason}")]
    InvalidState { path: String, reason: String },
    #[error("preparation cache liveness deadline elapsed")]
    LivenessDeadlineElapsed,
    #[error("preparation cache liveness could not be verified: {reason}")]
    LivenessIncomplete { reason: String },
    #[error("dependency preparation storage at {path} is unavailable: {reason}")]
    StorageUnavailable { path: PathBuf, reason: String },
    #[error("shared package-cache directory {path:?} is unsafe: {reason}")]
    SharedPackageCachePathInvalid { path: PathBuf, reason: String },
    #[error(
        "no host install slot for session {session_id}: {holders} of {limit} preparation install(s) are running and none finished within {waited_ms} ms ({reason}); {next_action}"
    )]
    InstallSlotUnavailable {
        session_id: i64,
        limit: u32,
        holders: usize,
        waited_ms: u64,
        timed_out: bool,
        reason: String,
        next_action: String,
    },
    #[error(transparent)]
    HostResource(#[from] crate::HostResourceError),
}
