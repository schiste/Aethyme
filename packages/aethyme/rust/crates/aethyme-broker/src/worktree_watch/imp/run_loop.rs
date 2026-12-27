//! The watcher loop.

use super::*;

/// Watch until `stop` is set. Returns at once when another watcher holds
/// the lock.
pub(crate) fn run(directory: &Path, stop: &AtomicBool) -> io::Result<()> {
    run_with(directory, stop, Arc::new(Stats::default()), OWN_STREAM_CAP)
}

/// [`run`], counting into `stats`, with at most `own_stream_cap`
/// worktrees on their own stream (0: every worktree on the shared one).
pub(crate) fn run_with(
    directory: &Path,
    stop: &AtomicBool,
    stats: Arc<Stats>,
    own_stream_cap: usize,
) -> io::Result<()> {
    let Some(started) = start(directory, stop)? else {
        return Ok(());
    };
    let (sender, events) = mpsc::channel();
    let mut streams = Streams::new(sender, own_stream_cap);
    let mut retries = Retries::default();
    let mut core = Core::new(started.epoch.clone(), stats);
    let mut next_review = Instant::now();
    let mut next_status = Instant::now();

    while !stop.load(Ordering::Relaxed) {
        if Instant::now() >= next_review {
            next_review = Instant::now() + Duration::from_secs(1);
            review(directory, &mut streams, &mut retries, &mut core);
        }
        match events.recv_timeout(FLUSH_EVERY) {
            Ok((source, event)) => {
                core.record(source.as_deref(), event);
                coalesce(&events, &mut core)?;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err(io::Error::other("file watcher closed its channel"));
            }
        }
        core.flush(directory);
        Stats::bump(&core.stats.rounds);
        if Instant::now() >= next_status {
            next_status = Instant::now() + STATUS_EVERY;
            core.sweep_claims(directory);
            write_status(directory, &core);
        }
    }
    Ok(())
}

/// An event, with the worktree whose own stream reported it, or `None`
/// when the shared stream did.
pub(crate) type Tagged = (Option<Arc<str>>, notify::Result<notify::Event>);

pub(super) type Events = mpsc::Receiver<Tagged>;
