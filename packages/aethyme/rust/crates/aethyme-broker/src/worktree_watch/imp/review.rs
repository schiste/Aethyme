//! Deciding which worktrees to watch.

use super::*;

/// Start watching newly requested worktrees and stop watching forgotten
/// ones. The most recently asked-about worktrees are placed first, so
/// when own streams run short they go to the worktrees a command is most
/// likely to ask about again. A worktree keeps its placement until it is
/// forgotten: a freed own stream is not handed to a shared one.
pub(crate) fn review(
    directory: &Path,
    streams: &mut Streams,
    retries: &mut Retries,
    core: &mut Core,
) {
    Stats::bump(&core.stats.reviews);
    let mut wanted = wanted(directory);
    wanted.sort_by_key(|(_, _, age)| *age);
    let now = Instant::now();
    let mut changed_watch_set = false;
    let mut changed_shared_set = false;
    for (key, path, age) in &wanted {
        let keep = *age < WANTED_KEEP && path.is_dir();
        if keep && !core.watching.contains_key(key) {
            if !retries.due(key, now) {
                Stats::bump(&core.stats.watch_retries_deferred);
                continue;
            }
            match streams.watch(key, path) {
                Some(placement) => {
                    retries.forget(key);
                    if let Placement::Shared { fell_back } = placement {
                        changed_shared_set = true;
                        if fell_back {
                            Stats::bump(&core.stats.watch_fell_back_to_shared);
                        }
                    }
                    core.watch(key.clone(), path.clone(), placement);
                    changed_watch_set = true;
                }
                None => {
                    Stats::bump(&core.stats.watch_failures);
                    retries.failed(key, now);
                }
            }
        } else if !keep {
            retries.forget(key);
            if let Some((path, placement)) = core.forget(key) {
                streams.unwatch(key, &path, placement);
                changed_shared_set |= placement != Placement::Own;
                changed_watch_set = true;
            }
            // Its claims go with the next sweep.
            for folder in [SEEN, ANSWERS, WANTED] {
                hint(fs::remove_file(directory.join(folder).join(key)));
            }
        }
    }
    if changed_watch_set {
        Stats::bump(&core.stats.watch_set_changes);
    }
    // Changing what the shared stream watches can restart it, and events
    // in that gap are lost: every worktree on it changed. Starting or
    // stopping an own stream leaves every other stream running.
    if changed_shared_set {
        core.change_shared();
    }
    let gauge = |counter: &AtomicU64, value: usize| {
        counter.store(value as u64, Ordering::Relaxed);
    };
    gauge(&core.stats.own_streams, streams.own_streams());
    gauge(&core.stats.shared_streams, streams.shared_streams());
    gauge(&core.stats.watched_on_shared, streams.on_shared());
    gauge(&core.stats.own_stream_cap, streams.own_cap);
}
