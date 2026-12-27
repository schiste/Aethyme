//! The process-wide memo of stash listings and its clock.

use super::*;

/// How long an answer is trusted whatever the key says.
pub(super) const MEMO_MAX_AGE: Duration = Duration::from_secs(60);

#[cfg(test)]
thread_local! {
    /// Test seam: time added to this thread's reading of the clock.
    pub(super) static CLOCK_SKEW: std::cell::Cell<Duration> = const { std::cell::Cell::new(Duration::ZERO) };
}

pub(super) fn now() -> Instant {
    #[cfg(test)]
    return Instant::now() + CLOCK_SKEW.with(std::cell::Cell::get);
    #[cfg(not(test))]
    Instant::now()
}

/// Entries kept; a process judges a handful of repositories.
pub(super) const MEMO_MAX_ENTRIES: usize = 64;

/// What a stat of one file said: its identity and size, or that it is absent.
pub(super) type FileStamp = Option<(u64, u64, u64, i128)>;

pub(super) struct Entry {
    pub(super) key: Vec<FileStamp>,
    pub(super) listing: String,
    pub(super) at: Instant,
}

pub(super) fn memo() -> &'static Mutex<HashMap<PathBuf, Entry>> {
    static MEMO: OnceLock<Mutex<HashMap<PathBuf, Entry>>> = OnceLock::new();
    MEMO.get_or_init(|| Mutex::new(HashMap::new()))
}
