//! The watcher's counters.

use super::*;

/// What the watcher did since it started. Kept in memory and written to
/// `status.json` at most once every [`STATUS_EVERY`], so it adds no
/// write load of its own.
#[derive(Default)]
pub(crate) struct Stats {
    pub(crate) events_received: AtomicU64,
    /// Events that arrived while a round was already draining a burst.
    pub(crate) events_coalesced: AtomicU64,
    /// Reads, which never move a counter.
    pub(crate) events_ignored: AtomicU64,
    /// Errors, flagged losses and watch-set changes of the shared stream:
    /// every worktree on the shared stream changed.
    pub(crate) rescans: AtomicU64,
    /// Errors and flagged losses of one worktree's own stream: only that
    /// worktree changed.
    pub(crate) rescans_scoped: AtomicU64,
    /// Reviews that started or stopped watching a worktree.
    pub(crate) watch_set_changes: AtomicU64,
    /// Worktrees whose watch could not be started.
    pub(crate) watch_failures: AtomicU64,
    /// Worktrees put on the shared stream although own streams were
    /// allowed: the cap was reached or their own stream did not start.
    pub(crate) watch_fell_back_to_shared: AtomicU64,
    /// Reviews that skipped a worktree still waiting to be retried.
    pub(crate) watch_retries_deferred: AtomicU64,
    /// Gauges, set at each review.
    pub(crate) own_streams: AtomicU64,
    pub(crate) shared_streams: AtomicU64,
    pub(crate) watched_on_shared: AtomicU64,
    pub(crate) own_stream_cap: AtomicU64,
    pub(crate) rounds: AtomicU64,
    pub(crate) reviews: AtomicU64,
    /// A newly watched worktree's first counter.
    pub(crate) published_initial: AtomicU64,
    /// A change arrived and a command had claimed the published counter.
    pub(crate) published_claimed: AtomicU64,
    /// A change arrived and nobody had claimed the published counter.
    pub(crate) skipped_unclaimed: AtomicU64,
    pub(crate) publish_failures: AtomicU64,
    pub(crate) watched: AtomicU64,
}

impl Stats {
    pub(super) fn bump(counter: &AtomicU64) {
        counter.fetch_add(1, Ordering::Relaxed);
    }

    pub(super) fn to_json(&self, epoch: &str) -> serde_json::Value {
        let read = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        serde_json::json!({
            "epoch": epoch,
            "updated_at_ms": now_ms(),
            "own_stream_cap": read(&self.own_stream_cap),
            "own_streams": read(&self.own_streams),
            "shared_streams": read(&self.shared_streams),
            "watched_on_shared": read(&self.watched_on_shared),
            // Each stream runs one event-loop thread.
            "stream_threads": read(&self.own_streams) + read(&self.shared_streams),
            "watch_fell_back_to_shared": read(&self.watch_fell_back_to_shared),
            "watch_retries_deferred": read(&self.watch_retries_deferred),
            "events_received": read(&self.events_received),
            "events_coalesced": read(&self.events_coalesced),
            "events_ignored": read(&self.events_ignored),
            "rescans": read(&self.rescans),
            "rescans_scoped": read(&self.rescans_scoped),
            "watch_set_changes": read(&self.watch_set_changes),
            "watch_failures": read(&self.watch_failures),
            "rounds": read(&self.rounds),
            "reviews": read(&self.reviews),
            "published_initial": read(&self.published_initial),
            "published_claimed": read(&self.published_claimed),
            "skipped_unclaimed": read(&self.skipped_unclaimed),
            "publish_failures": read(&self.publish_failures),
            "watched": read(&self.watched),
        })
    }
}
