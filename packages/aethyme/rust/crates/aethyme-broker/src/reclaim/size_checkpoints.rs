//! Saving sizes while measuring goes on.

use super::*;

/// Shares a measuring plan's sizes while it runs.
///
/// A `--full-scan` can measure for minutes. Recording its sizes only at the
/// end left every budgeted plan started meanwhile with nothing to reuse, so
/// fresh measurements are recorded at most every `interval_ms`, and the rest
/// when the run finishes. Sizes authorize nothing; a failed write is kept
/// for one warning and costs the next plan a walk, nothing more.
#[derive(Debug)]
pub struct SizeCheckpoints {
    pub(super) root: PathBuf,
    pub(super) window_ms: i64,
    pub(super) interval_ms: i64,
    pub(super) pending: Vec<(PathBuf, u64)>,
    pub(super) oldest_pending_ms: Option<i64>,
    pub(super) last_shared_ms: i64,
    pub(super) shares: usize,
    pub(super) failure: Option<io::Error>,
}

impl SizeCheckpoints {
    pub fn new(root: &Path, window_ms: i64, interval_ms: i64, now_ms: i64) -> Self {
        Self {
            root: root.to_path_buf(),
            window_ms,
            interval_ms,
            pending: Vec::new(),
            oldest_pending_ms: None,
            last_shared_ms: now_ms,
            shares: 0,
            failure: None,
        }
    }

    /// Note one fresh measurement taken at `now_ms`, and share everything
    /// pending once `interval_ms` has passed since the last share.
    pub fn measured(&mut self, path: &Path, bytes: u64, now_ms: i64) {
        self.oldest_pending_ms.get_or_insert(now_ms);
        self.pending.push((path.to_path_buf(), bytes));
        if now_ms.saturating_sub(self.last_shared_ms) >= self.interval_ms {
            self.share(now_ms);
        }
    }

    /// Share what is still pending. Returns how many shares were attempted
    /// and the first write failure, if any.
    pub fn finish(mut self, now_ms: i64) -> (usize, Option<io::Error>) {
        self.share(now_ms);
        (self.shares, self.failure)
    }

    fn share(&mut self, now_ms: i64) {
        self.last_shared_ms = now_ms;
        let Some(measured_at) = self.oldest_pending_ms.take() else {
            return;
        };
        let pending = std::mem::take(&mut self.pending);
        self.shares += 1;
        if let Err(error) =
            record_sizes_at(&self.root, now_ms, self.window_ms, measured_at, &pending)
        {
            self.failure.get_or_insert(error);
        }
    }
}
