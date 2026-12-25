//! Staging directories and why one is unproven.

use super::*;

/// The staging places of one session's retirement archive, in order of use.
pub(in super::super) fn retirement_staging_names(session_id: i64) -> [String; 2] {
    [
        format!("{session_id}.retirement-v6.partial"),
        format!("{session_id}.retirement-v6-next.partial"),
    ]
}

pub(super) enum Staging {
    /// Absent, or for the apply itself to verify, restart or refuse.
    Use,
    /// An earlier state's staging that holds something not proven elsewhere.
    Kept(String),
}

/// Why staging is not removed.
#[derive(Debug)]
pub(in super::super) enum Unproven {
    /// Established: the staging holds something the checkout does not.
    Fact(String),
    /// Nothing was established (an I/O or Git failure, no time left): the
    /// attempt ends and a later one asks again.
    Operational(String),
}

impl std::fmt::Display for Unproven {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Fact(reason) | Self::Operational(reason) => formatter.write_str(reason),
        }
    }
}

/// For `map_err`: an I/O failure while doing `what`.
pub(super) fn operational(what: String) -> impl FnOnce(std::io::Error) -> Unproven {
    move |error| Unproven::Operational(format!("{what}: {error}"))
}
