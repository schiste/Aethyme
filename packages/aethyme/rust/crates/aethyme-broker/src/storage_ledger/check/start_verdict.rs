//! Whether a pass is wanted now.

use super::*;

/// What the start-of-command check decided.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Decision {
    /// The worker was started.
    pub kick: bool,
    /// Roots whose volume is below the floor (warn) or the hard minimum.
    pub below_floor: Vec<(RootKind, u64)>,
    /// Bytes removed at once for a command that needs space.
    pub reclaimed: u64,
    /// The refusal, when space is still short.
    pub refuse: Option<String>,
}

/// The volumes a broker command writes to, from an explicit list of
/// writers: `start` (the worktree root), a bare `submit` (gates: the host
/// cache), a bare `submit prepare` (preparation: storage roots). Every other
/// command, `submit prepare status` included, writes none and never refuses.
pub fn writes_to(args: &[String]) -> Vec<RootKind> {
    let words: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .take_while(|arg| !arg.starts_with('-'))
        .collect();
    match words.as_slice() {
        ["start"] => vec![RootKind::WorktreeRoot, RootKind::HostState],
        ["submit"] => vec![RootKind::HostCache],
        ["submit", "prepare"] => vec![RootKind::Storage, RootKind::HostState],
        _ => Vec::new(),
    }
}

/// Whether a live worker holds the lock (read from the lock file only).
pub(super) fn worker_alive(host_state: &Path) -> bool {
    fs::read(host_state.join(LOCK_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<LockRecord>(&bytes).ok())
        .is_some_and(|record| {
            now_ms().saturating_sub(record.heartbeat_ms) <= duration_ms(STALE_HEARTBEAT)
        })
}

/// The O(1) check: `free` reads a volume's free bytes, `kick` starts the
/// worker. Reads only the summary and lock files.
pub fn decide(
    host_state: &Path,
    writes: &[RootKind],
    cwd: Option<&Path>,
    free: &mut dyn FnMut(&Path) -> Option<u64>,
    kick: &mut dyn FnMut(),
) -> Decision {
    let mut summary = Summary::load(host_state);
    let defaults = Budgets::default();
    let floor = if summary.floor_bytes == 0 {
        defaults.free_floor_bytes
    } else {
        summary.floor_bytes
    };
    let minimum = if summary.hard_minimum_bytes == 0 {
        defaults.hard_minimum_bytes
    } else {
        summary.hard_minimum_bytes
    };
    let mut decision = Decision::default();
    let roots = if summary.roots.is_empty() {
        vec![Root::new(host_state, RootKind::HostState)]
    } else {
        summary.roots.clone()
    };
    let mut seen = BTreeSet::new();
    for root in &roots {
        if let Some(available) = free(&root.path)
            && available < floor
            && seen.insert(root.kind)
        {
            decision.below_floor.push((root.kind, available));
        }
    }
    let now = now_ms();
    let stale = now.saturating_sub(summary.updated_at_ms) > duration_ms(REFRESH_EVERY);
    // A staged deletion left waiting (its stager could not start a worker,
    // or the worker that ran had already swept): one listing of the host
    // cache root, and of each storage root (gate caches placed there stage
    // their pruned units beside them, on the same volume).
    let staged_waiting = roots
        .iter()
        .filter(|root| matches!(root.kind, RootKind::HostCache | RootKind::Storage))
        .any(|root| {
            staged_deletions(&root.path)
                .iter()
                .any(|staged| staged.age_ms >= duration_ms(STAGED_DELETION_WAIT))
        });
    let wanted = stale
        || staged_waiting
        || !decision.below_floor.is_empty()
        || !summary.over_budget.is_empty();
    // One spawn a minute at most, and never while a worker runs.
    let recently_kicked = now.saturating_sub(summary.last_kick_ms) < duration_ms(KICK_EVERY);
    if wanted && !recently_kicked && !worker_alive(host_state) {
        kick();
        decision.kick = true;
        summary.last_kick_ms = now;
        crate::warn_unrecorded("record a storage worker start", summary.save(host_state));
    }
    // Only a writer, only for the volumes it writes (its own repository's
    // worktree root, not another's), only below the minimum.
    let written: Vec<&Root> = roots
        .iter()
        .filter(|root| writes.contains(&root.kind) && root.written_from(cwd))
        .collect();
    let short = |free: &mut dyn FnMut(&Path) -> Option<u64>, root: &Root| {
        free(&root.path).is_some_and(|available| available < minimum)
    };
    if !written.iter().any(|root| short(free, root)) {
        return decision;
    }
    // Bounded reclaim: regenerable data the last pass found, oldest first,
    // for at most RECLAIM_TIME and only on the short volumes.
    let started = Instant::now();
    let registry = host_state.join("host-resources.db");
    let leases = evict::leased_gate_caches(&registry);
    let mut reclaimable = summary.reclaimable.clone();
    reclaimable.sort_by_key(|entry| entry.newest_ms);
    for entry in reclaimable {
        if started.elapsed() >= RECLAIM_TIME {
            break;
        }
        let Some(root) = roots.iter().find(|root| root.path == entry.root) else {
            continue;
        };
        if super::super::device_of(&root.path).is_none() || !short(free, root) {
            continue;
        }
        let shares_volume = written.iter().any(|written| {
            super::super::device_of(&written.path) == super::super::device_of(&root.path)
        });
        if !shares_volume {
            continue;
        }
        let candidate = Candidate {
            class: entry.class,
            root_kind: entry.root_kind,
            root: entry.root.clone(),
            relative: entry.relative.clone(),
            bytes: entry.bytes,
            newest_ms: entry.newest_ms,
            reason: Reason::OverBudget,
            expires_ms: None,
            allow_unlanded: false,
        };
        if evict::refuse(&candidate, leases.as_ref(), now).is_some() {
            continue;
        }
        // The deadline holds inside the deletion too: an interrupted one
        // leaves its renamed remainder, which every worker pass sweeps.
        match evict::remove_protected(
            &candidate,
            &registry,
            &mut || {},
            Some(started + RECLAIM_TIME),
        ) {
            Ok(true) => decision.reclaimed += entry.bytes,
            Ok(false) => break,
            Err(_) => {}
        }
    }
    let still_short: Vec<String> = written
        .iter()
        .filter_map(|root| {
            free(&root.path)
                .filter(|available| *available < minimum)
                .map(|available| {
                    format!(
                        "the {} volume has {} free, below the {} minimum",
                        super::super::root_kind_name(root.kind),
                        human(available),
                        human(minimum)
                    )
                })
        })
        .collect();
    if !still_short.is_empty() {
        decision.refuse = Some(format!(
            "not enough free disk space for this command: {} (removed {} of regenerable data \
             first; the storage worker continues). Free space on that volume, lower \
             `hard_minimum_bytes` in <host state>/storage.toml [budget], or set \
             AETHYME_STORAGE_LEDGER=0 to skip this check; `aethyme storage status` shows what \
             Aethyme holds",
            still_short.join("; "),
            human(decision.reclaimed)
        ));
    }
    decision
}
