//! Whether any process has a transcript open.
//!
//! One pass shares one host-wide open-file observation across every
//! transcript it judges, and takes a new one only once the last is older
//! than the refresh interval ([`OpenFiles`]): listing every open file on a
//! host costs most of a second, and taking one per transcript was most of
//! an archiving pass.
//!
//! Linux reads `/proc/<pid>/fd` directly. Other Unix hosts use the broker's
//! bounded, NUL-delimited, host-wide `lsof` observation, the one checkout
//! retirement shares across a run
//! (`session_holder::retirement_run_process_use_snapshot`), whose parser
//! anchors every field, so a file name cannot forge a record. An incomplete
//! observation is never read as "nothing is open": every transcript judged
//! against it is skipped as `open_check_unavailable`.

use super::eligibility::OpenState;
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod queries;
mod snapshot;
mod system;

use system::descends;
#[cfg(any(target_os = "linux", test))]
pub(crate) use system::pid_open_under;
#[cfg(test)]
pub(crate) use system::proc_open_under;

/// How long one host-wide `lsof` observation may run.
#[cfg_attr(target_os = "linux", allow(dead_code))]
const OBSERVATION_BUDGET: Duration = Duration::from_secs(10);

/// One open descriptor: which process, which file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OpenFile {
    pub pid: u32,
    pub path: PathBuf,
}

/// A source of open-file observations.
pub(crate) trait OpenFileProbe {
    /// Every file open on the host, or why the observation is incomplete.
    fn observe(&mut self) -> Result<Vec<OpenFile>, String>;
}

/// The host's own process table.
#[derive(Debug, Default)]
pub(crate) struct SystemProbe;

/// One host-wide observation and what was judged against it.
struct Observation {
    taken: Instant,
    /// Every open file, or why the observation is incomplete.
    files: Result<Vec<OpenFile>, String>,
    /// The open paths, for a constant-time lookup per transcript.
    paths: HashSet<PathBuf>,
    judged: u64,
}

/// Open-file observations shared across a pass.
///
/// A transcript is never judged against an observation older than
/// `refresh_after`; an older one is replaced first. An incomplete
/// observation answers [`OpenState::Unknown`] for every transcript, so
/// nothing judged against it is archived or removed (fail closed).
///
/// The shared observation only decides which transcripts are worth
/// compressing. Before originals are removed the archiver [`renew`]s it, so
/// a batch of removals is judged against one observation taken after the
/// batch's last copy was verified. A process that opens a transcript after
/// that observation changes its size or modification time only once it
/// writes, which the archiver re-checks immediately before each unlink; one
/// that opens it and has not yet written by the unlink is the residual
/// window, now one listing per batch rather than one per transcript.
///
/// [`renew`]: OpenFiles::renew
pub(crate) struct OpenFiles<P> {
    probe: P,
    refresh_after: Duration,
    observation: Option<Observation>,
    /// Observations taken, and the time they took (telemetry).
    pub probes: u64,
    pub probe_time: Duration,
    /// Observations taken because the previous one had grown too old.
    pub refreshes: u64,
    /// Observations asked for by [`renew`](Self::renew) (one per removal
    /// batch).
    pub renewals: u64,
    /// Transcripts judged against an observation, in total and at most per
    /// observation.
    pub judged: u64,
    pub max_judged_per_observation: u64,
}
