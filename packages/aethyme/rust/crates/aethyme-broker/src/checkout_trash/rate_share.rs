//! One rate shared by the deleter threads still at work.

use super::*;
use std::sync::Arc;
use std::sync::atomic::AtomicU32;

/// One thread's part of a drain's rate: an equal part among the threads
/// that still run. Entries are dealt out whole, so threads finish at very
/// different times, and a drain of one entry keeps only one busy; dropping
/// a finished thread's share gives its part of the rate to the others, and
/// together they stay within it. A fixed third each held a one-entry drain
/// to a third of the rate: 34 s for a checkout that 11 s allow.
pub(crate) struct RateShare {
    running: Arc<AtomicU32>,
}

impl RateShare {
    /// The whole rate, for a drain on one thread.
    pub(super) fn whole() -> Self {
        Self {
            running: Arc::new(AtomicU32::new(1)),
        }
    }

    /// One share for each of `threads` threads.
    pub(super) fn split(threads: usize) -> Vec<Self> {
        let count = u32::try_from(threads.max(1)).unwrap_or(u32::MAX);
        let running = Arc::new(AtomicU32::new(count));
        (0..count)
            .map(|_| Self {
                running: Arc::clone(&running),
            })
            .collect()
    }

    /// How many threads share the rate now, this one included.
    pub(super) fn running(&self) -> u32 {
        self.running.load(Ordering::Relaxed).max(1)
    }
}

impl Drop for RateShare {
    fn drop(&mut self) {
        self.running.fetch_sub(1, Ordering::Relaxed);
    }
}
