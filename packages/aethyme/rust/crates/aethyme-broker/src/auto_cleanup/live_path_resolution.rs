//! Resolving the live worktree paths within a deadline.

use super::*;

/// Bound the initial, read-only Git reference snapshot to the retirement lane.
/// An incomplete snapshot never advances retirement after the deadline.
pub(super) fn retirement_refs_with_deadline<T>(
    deadline: Option<Instant>,
    read: impl FnOnce() -> T,
) -> Option<T> {
    let _git_deadline = deadline.map(crate::git::limit_git_until);
    let effective = crate::git::active_git_deadline();
    if deadline_expired(effective) {
        return None;
    }
    let result = read();
    (!deadline_expired(effective)).then_some(result)
}

/// Resolve every live path once, retaining the store's order so a candidate
/// reports the same first matching session as the former per-pair check. An
/// expired or partial index is never used to authorize cleanup.
pub(crate) fn resolve_live_worktree_paths(
    live: &[Session],
    deadline: Option<Instant>,
) -> Option<Vec<ResolvedWorktreePath>> {
    resolve_worktree_paths_until(
        live.iter().map(|session| Path::new(&session.worktree_path)),
        || deadline_expired(deadline),
        ResolvedWorktreePath::resolve,
    )
}

/// Paths resolved one after another below this many; above, in parallel.
const PARALLEL_RESOLVE_MIN: usize = 16;

/// Threads resolving paths at once, the calling thread included.
const PARALLEL_RESOLVE_THREADS: usize = 8;

/// Resolve `paths` in order until `expired` (`None` once it is: a partial
/// index is never used). Each resolution is a few metadata calls, which on
/// a drive busy deleting take ~100 ms each (the busiest repository's ~300
/// open checkouts took 89 s one after another), so more than a few paths
/// are resolved by up to [`PARALLEL_RESOLVE_THREADS`] threads; the result
/// keeps the input order. Pure filesystem reads: nothing thread-local
/// (Git deadlines, spans) is involved.
pub(super) fn resolve_worktree_paths_until<'a>(
    paths: impl IntoIterator<Item = &'a Path>,
    expired: impl Fn() -> bool + Sync,
    resolve: impl Fn(&Path) -> ResolvedWorktreePath + Sync,
) -> Option<Vec<ResolvedWorktreePath>> {
    let paths = paths.into_iter().collect::<Vec<_>>();
    if paths.len() < PARALLEL_RESOLVE_MIN {
        let mut resolved = Vec::new();
        for path in paths {
            if expired() {
                return None;
            }
            resolved.push(resolve(path));
            if expired() {
                return None;
            }
        }
        return Some(resolved);
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let stopped = std::sync::atomic::AtomicBool::new(false);
    let slots = paths
        .iter()
        .map(|_| std::sync::Mutex::new(None))
        .collect::<Vec<_>>();
    let work = || {
        loop {
            if stopped.load(std::sync::atomic::Ordering::Relaxed) {
                return;
            }
            let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some(path) = paths.get(index) else {
                return;
            };
            if expired() {
                stopped.store(true, std::sync::atomic::Ordering::Relaxed);
                return;
            }
            let resolved = resolve(path);
            if let Ok(mut slot) = slots[index].lock() {
                *slot = Some(resolved);
            }
        }
    };
    std::thread::scope(|scope| {
        for _ in 1..PARALLEL_RESOLVE_THREADS {
            // A thread that cannot be started leaves its share to the
            // others and the calling thread.
            if std::thread::Builder::new()
                .spawn_scoped(scope, work)
                .is_err()
            {
                crate::phase_telemetry::add(
                    "worktree_path_resolve_thread_unavailable",
                    std::time::Duration::ZERO,
                );
            }
        }
        work();
    });
    if stopped.into_inner() || expired() {
        return None;
    }
    slots
        .into_iter()
        .map(|slot| slot.into_inner().ok().flatten())
        .collect()
}
