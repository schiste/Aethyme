//! Inspecting checkouts in parallel.

use super::*;

/// Run `inspect` over `items` on a few worker threads, keeping input order.
pub(crate) fn inspect_in_parallel<T, R, F>(items: &[T], inspect: F) -> Vec<R>
where
    T: Sync,
    R: Send,
    F: Fn(&T) -> R + Sync,
{
    let workers = std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(1)
        .clamp(1, INSPECTION_WORKERS)
        .min(items.len().max(1));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let deadline = crate::git::active_git_deadline();
    let isolation = crate::git::current_git_isolation();
    let phases = crate::phase_telemetry::active();
    let mut results: Vec<(usize, R)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    crate::git::adopt_git_isolation_on_this_thread(isolation);
                    let _phases = phases.clone().map(crate::phase_telemetry::install);
                    let _git_deadline = deadline.map(crate::git::limit_git_until);
                    let mut done = Vec::new();
                    loop {
                        let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(item) = items.get(index) else {
                            break;
                        };
                        done.push((index, inspect(item)));
                    }
                    done
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| handle.join().expect("worktree inspection worker panicked"))
            .collect()
    });
    results.sort_by_key(|(index, _)| *index);
    results.into_iter().map(|(_, result)| result).collect()
}

/// Run inspections until a shared deadline, returning `None` for work that
/// never started. Active Git commands on each worker are killed at the same
/// deadline, so joining the workers does not extend the report's budget.
pub(super) fn inspect_in_parallel_until<T, R, F>(
    items: &[T],
    deadline: std::time::Instant,
    inspect: F,
) -> Vec<Option<R>>
where
    T: Sync,
    R: Send,
    F: Fn(&T) -> R + Sync,
{
    let workers = std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(1)
        .clamp(1, INSPECTION_WORKERS)
        .min(items.len().max(1));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let isolation = crate::git::current_git_isolation();
    let phases = crate::phase_telemetry::active();
    let completed: Vec<(usize, R)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    crate::git::adopt_git_isolation_on_this_thread(isolation);
                    let _phases = phases.clone().map(crate::phase_telemetry::install);
                    let _git_deadline = crate::git::limit_git_until(deadline);
                    let mut done = Vec::new();
                    loop {
                        if std::time::Instant::now() >= deadline {
                            break;
                        }
                        let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(item) = items.get(index) else {
                            break;
                        };
                        done.push((index, inspect(item)));
                    }
                    done
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| handle.join().expect("worktree inspection worker panicked"))
            .collect()
    });
    let mut results: Vec<Option<R>> = (0..items.len()).map(|_| None).collect();
    for (index, result) in completed {
        results[index] = Some(result);
    }
    results
}
