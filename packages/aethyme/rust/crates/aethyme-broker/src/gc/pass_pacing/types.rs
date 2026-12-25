//! The fingerprint, last pass and verdict.

use super::*;

/// What can create work for the soft lanes, read in a few cheap queries.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(in super::super) struct Fingerprint {
    pub(in super::super) revision: i64,
    pub(in super::super) witness_revision: i64,
    pub(in super::super) work_signal_ms: i64,
    pub(in super::super) default_tip: Option<String>,
}

/// One unattended pass, as the next admission needs it.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(in super::super) struct LastPass {
    pub(in super::super) ended_ms: i64,
    pub(in super::super) acted: bool,
    pub(in super::super) fingerprint: Fingerprint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum Verdict {
    Run(&'static str),
    Skip(&'static str),
}

impl Verdict {
    /// The counter recorded for this verdict.
    pub(in super::super) fn counter(self) -> &'static str {
        match self {
            Self::Run("no_prior_pass") => "gc_pass_pacing_ran_no_prior_pass",
            Self::Run("clock_went_back") => "gc_pass_pacing_ran_clock_went_back",
            Self::Run("new_work") => "gc_pass_pacing_ran_new_work",
            Self::Run(_) => "gc_pass_pacing_ran_window_elapsed",
            Self::Skip("acted_window") => "gc_pass_pacing_skipped_acted_window",
            Self::Skip(_) => "gc_pass_pacing_skipped_idle_window",
        }
    }
}
