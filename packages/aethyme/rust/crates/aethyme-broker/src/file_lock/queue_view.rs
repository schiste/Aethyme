//! Scanning the lifecycle queue.

use super::*;

/// One waiter's recent liveness verdicts by ticket name, each trusted for
/// [`LIFECYCLE_LIVENESS_CACHE`], so a waiter rescanning a long queue does not
/// probe every process on every pass.
#[derive(Default)]
pub(super) struct LifecycleLivenessCache {
    /// Per ticket name: its state, whether it had aged, and when it was read.
    pub(super) verdicts: std::collections::HashMap<String, (LifecycleTicketState, bool, Instant)>,
}

impl LifecycleLivenessCache {
    fn cached(&self, name: &str, now: Instant) -> Option<(LifecycleTicketState, bool)> {
        self.verdicts
            .get(name)
            .filter(|(_, _, checked)| {
                now.saturating_duration_since(*checked) < LIFECYCLE_LIVENESS_CACHE
            })
            .map(|(state, aged, _)| (*state, *aged))
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct LifecycleQueueView {
    /// Live tickets ordered before `own`.
    pub(super) ahead: usize,
    /// Live tickets other than `own`.
    pub(super) live: usize,
    /// Live tickets ahead of `own` that were enqueued after it, by name.
    pub(super) later_ahead: Vec<String>,
    /// Live tickets ahead of `own` that were enqueued before it.
    pub(super) earlier_ahead: usize,
}

/// Count the live tickets in `directory` other than `own`, and those ahead of
/// it, removing dead ones. Anything that is not a regular file with a ticket
/// name is left alone and ignored. With a cache, a verdict younger than
/// [`LIFECYCLE_LIVENESS_CACHE`] is reused instead of probing again.
pub(super) fn scan_lifecycle_queue(
    directory: &Path,
    own: Option<LifecycleRank>,
    mut cache: Option<&mut LifecycleLivenessCache>,
) -> LifecycleQueueView {
    let mut view = LifecycleQueueView::default();
    let Ok(entries) = std::fs::read_dir(directory) else {
        return view;
    };
    let checked_at = Instant::now();
    let mut seen = std::collections::HashSet::new();
    for entry in entries.flatten() {
        let Ok(file_name) = entry.file_name().into_string() else {
            continue;
        };
        let Some(name) = parse_lifecycle_ticket_name(&file_name) else {
            continue;
        };
        if own.is_some_and(|own| own.key == name.key) {
            continue;
        }
        let cached = cache
            .as_deref()
            .and_then(|cache| cache.cached(&file_name, checked_at));
        let (state, aged) = match cached {
            Some(verdict) => verdict,
            None => {
                let Ok(metadata) = std::fs::symlink_metadata(entry.path()) else {
                    continue;
                };
                if !metadata.file_type().is_file() {
                    continue;
                }
                let text = std::fs::read_to_string(entry.path()).unwrap_or_default();
                let heartbeat = lifecycle_ticket_heartbeat(&text);
                let aged = lifecycle_ticket_aged(&text);
                // Read the clock after the ticket, per entry: a scan of a slow
                // volume can outlast a heartbeat written during it.
                let state = lifecycle_ticket_state(&name, heartbeat, host_monotonic_ns());
                if let Some(cache) = cache.as_deref_mut() {
                    cache
                        .verdicts
                        .insert(file_name.clone(), (state, aged, checked_at));
                }
                (state, aged)
            }
        };
        match state {
            LifecycleTicketState::Dead => {
                // Best effort: another waiter may have removed it first.
                std::fs::remove_file(entry.path()).ok();
            }
            LifecycleTicketState::Stalled => {
                seen.insert(file_name);
            }
            LifecycleTicketState::Live => {
                view.live += 1;
                let rank = LifecycleRank {
                    key: name.key,
                    aged,
                };
                if let Some(own) = own
                    && rank < own
                {
                    view.ahead += 1;
                    if name.key.enqueue_ns > own.key.enqueue_ns {
                        view.later_ahead.push(file_name.clone());
                    } else {
                        view.earlier_ahead += 1;
                    }
                }
                seen.insert(file_name);
            }
        }
    }
    if let Some(cache) = cache {
        cache.verdicts.retain(|name, _| seen.contains(name));
    }
    view
}

pub(super) fn lifecycle_waiters_directory(main_root: &Path) -> io::Result<PathBuf> {
    let directory = repository_runtime_directory(main_root)?.join(LIFECYCLE_WAITERS_DIR);
    ensure_real_directory(&directory)?;
    Ok(directory)
}

/// The waiters directory when it already exists as a real directory; a
/// nonblocking claim never creates it.
pub(super) fn existing_lifecycle_waiters_directory(main_root: &Path) -> Option<PathBuf> {
    let directory = repository_runtime_directory(main_root)
        .ok()?
        .join(LIFECYCLE_WAITERS_DIR);
    std::fs::symlink_metadata(&directory)
        .ok()
        .filter(|metadata| metadata.file_type().is_dir())
        .map(|_| directory)
}
