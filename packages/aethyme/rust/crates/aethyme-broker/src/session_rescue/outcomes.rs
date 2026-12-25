//! What a rescue decides and how it can fail.

use super::*;

/// A rescue ref that holds a session's head on the remote, as read back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RescuedRef {
    pub remote: String,
    pub reference: String,
    pub commit: String,
}

/// What the rescue decided for a session about to close.
#[derive(Debug)]
pub(crate) enum RescueDecision {
    /// Not a rescue case: the close goes ahead exactly as without this module.
    NotApplicable,
    /// The head is on the remote under this ref, verified.
    Rescued(RescuedRef),
    /// Keep the session; judge it again at `revisit_at_ms` when given.
    Keep { revisit_at_ms: Option<i64> },
}

/// Why a rescue did not complete. Each is a counter and a meta record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Failure {
    NoOrigin,
    TargetUnresolved,
    RemoteAsk,
    RefConflict,
    PushFailed,
    HookRefused,
    PushUnknown,
    NotVerified,
}

impl Failure {
    pub(super) const fn code(self) -> &'static str {
        match self {
            Self::NoOrigin => "no_origin",
            Self::TargetUnresolved => "target_unresolved",
            Self::RemoteAsk => "remote_ask",
            Self::RefConflict => "ref_conflict",
            Self::PushFailed => "push_failed",
            Self::HookRefused => "hook_refused",
            Self::PushUnknown => "push_unknown",
            Self::NotVerified => "not_verified",
        }
    }

    pub(super) const fn counter(self) -> &'static str {
        match self {
            Self::NoOrigin => "session_rescue_failed_no_origin",
            Self::TargetUnresolved => "session_rescue_failed_target_unresolved",
            Self::RemoteAsk => "session_rescue_failed_remote_ask",
            Self::RefConflict => "session_rescue_failed_ref_conflict",
            Self::PushFailed => "session_rescue_failed_push_failed",
            Self::HookRefused => "session_rescue_failed_hook_refused",
            Self::PushUnknown => "session_rescue_failed_push_unknown",
            Self::NotVerified => "session_rescue_failed_not_verified",
        }
    }
}
