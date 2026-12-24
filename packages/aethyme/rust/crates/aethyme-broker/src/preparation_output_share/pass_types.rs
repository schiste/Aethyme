//! The state of one sharing pass.

use super::*;

pub(super) struct Pass {
    pub(super) pool: PathBuf,
    pub(super) deadline: Instant,
    pub(super) last_tick: Instant,
    pub(super) report: OutputShareReport,
    pub(super) unique_before: u64,
    pub(super) unique_after: u64,
    /// A file's unshared size was unavailable and its allocation was counted.
    pub(super) estimated: bool,
    /// Why the pass stopped early.
    pub(super) stop: Option<String>,
    pub(super) temp_counter: u64,
    /// Pool entries whose content was checked against their name.
    pub(super) entries: VerifiedEntries,
    pub(super) spent: Spent,
}

/// Where the pass's time went, added to the command's spans once at the end:
/// one span per file would be recorded tens of thousands of times.
#[derive(Default)]
pub(super) struct Spent {
    pub(super) sweep: Duration,
    pub(super) sample: Duration,
    pub(super) sizing: Duration,
    pub(super) hash: Duration,
    pub(super) verify: Duration,
    pub(super) add: Duration,
    pub(super) replace: Duration,
    pub(super) record: Duration,
}

impl Spent {
    pub(super) fn record(&self) {
        for (name, elapsed) in [
            ("prepare_output_share_sweep", self.sweep),
            ("prepare_output_share_sample", self.sample),
            ("prepare_output_share_sizing", self.sizing),
            ("prepare_output_share_hash", self.hash),
            ("prepare_output_share_verify", self.verify),
            ("prepare_output_share_add", self.add),
            ("prepare_output_share_replace", self.replace),
            ("prepare_output_share_record", self.record),
        ] {
            crate::phase_telemetry::add(name, elapsed);
        }
    }
}

pub(super) fn timed<T>(total: &mut Duration, work: impl FnOnce() -> T) -> T {
    let started = Instant::now();
    let result = work();
    *total += started.elapsed();
    result
}

/// Compiled Python embeds its source's absolute path and modification time,
/// so a checkout's copy matches no other checkout's.
pub(super) fn is_python_bytecode(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension == "pyc" || extension == "pyo")
}
