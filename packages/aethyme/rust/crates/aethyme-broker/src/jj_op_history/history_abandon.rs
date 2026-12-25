//! Running jj to abandon operations: this rewrites jj history.

use super::*;

/// The last checks before `run` abandons, done while the caller holds the
/// broker's JJ workspace lock. JJ commits an operation on the head it
/// loaded, so one committed on the old history during the rewrite forks
/// it; each check refuses (nothing abandoned) when one could be under way:
/// - `repo_busy`: an operation landed within `guard.quiet` (or the times
///   cannot be read);
/// - `working_copy_busy`: a JJ command holds a working copy's lock;
/// - `heads_moved`: the heads are no longer exactly `listed`, the single
///   head the cut was chosen from;
/// - `jj_running` / `process_list_failed`: any `jj` process runs, or the
///   listing failed, checked last, immediately before `run`.
pub(crate) fn guarded_abandon(
    repo: &Path,
    listed: &BTreeSet<String>,
    workspaces: &[Workspace],
    guard: &Guard,
    now: SystemTime,
    run: impl FnOnce() -> Result<(), String>,
) -> Result<Abandon, String> {
    let quiet = {
        let _span = crate::phase_telemetry::span("jj_op_history_quiet_check");
        last_operation_at(repo)
            .is_some_and(|at| now.duration_since(at).is_ok_and(|age| age >= guard.quiet))
    };
    if !quiet {
        return Ok(Abandon::Refused("repo_busy"));
    }
    let busy = {
        let _span = crate::phase_telemetry::span("jj_op_history_working_copy_probe");
        workspaces.iter().any(working_copy_busy)
    };
    if busy {
        return Ok(Abandon::Refused("working_copy_busy"));
    }
    if read_heads(repo).ok().as_ref() != Some(listed) {
        return Ok(Abandon::Refused("heads_moved"));
    }
    match (guard.jj_running)() {
        Ok(false) => {}
        Ok(true) => return Ok(Abandon::Refused("jj_running")),
        Err(error) => {
            crate::warn_unrecorded("list processes before a JJ abandon", Err::<(), _>(error));
            return Ok(Abandon::Refused("process_list_failed"));
        }
    }
    run()?;
    Ok(Abandon::Abandoned)
}

/// Drop all but the newest `keep` operations of the repository at
/// `main_root` with JJ itself, cutting below every operation in `pinned`.
/// Lists and chooses the cut without the broker's JJ workspace lock, then
/// holds it only for [`guarded_abandon`]; `held` receives how long.
pub(crate) fn abandon_with_jj(
    main_root: &Path,
    keep: u64,
    pinned: &BTreeSet<String>,
    workspaces: &[Workspace],
    guard: &Guard,
    held: &mut Duration,
) -> Result<Abandon, String> {
    let repo = main_root.join(".jj").join("repo");
    let Ok(heads) = read_heads(&repo) else {
        return Ok(Abandon::Refused("heads_moved"));
    };
    if heads.len() != 1 {
        // JJ merges divergent heads on its next command; wait for that.
        return Ok(Abandon::Refused("multiple_heads"));
    }
    let listed = crate::vcs::run_jj_in_canonical_checkout_within(
        main_root,
        &[
            "--ignore-working-copy",
            "op",
            "log",
            "--no-graph",
            "-T",
            "id ++ \"\\n\"",
        ],
        OP_LOG_LIMIT,
    )?;
    // Newest first; the root operation, last, is never a cut.
    let ids: Vec<&str> = listed
        .lines()
        .map(str::trim)
        .filter(|line| is_id(line) && !is_root(line))
        .collect();
    // Newest first: the listing must start at the head read before it.
    if ids.first().is_none_or(|first| !heads.contains(*first)) {
        return Ok(Abandon::Refused("heads_moved"));
    }
    let Some(cut) = choose_cut(&ids, keep, pinned) else {
        return Ok(Abandon::Pinned);
    };
    let cutoff = ids[cut];
    let spared = cut_spares(&repo, cutoff, pinned)
        .map_err(|error| format!("cannot walk below the cut: {}", error.reason()))?;
    if !spared {
        return Ok(Abandon::Pinned);
    }
    locked_abandon(main_root, &heads, workspaces, guard, held, || {
        crate::vcs::run_jj_in_canonical_checkout_within(
            main_root,
            &[
                "--ignore-working-copy",
                "op",
                "abandon",
                &format!("..{cutoff}"),
            ],
            ABANDON_LIMIT,
        )
        .map(|_| ())
    })
}

/// [`guarded_abandon`] (every check and `run`) under the broker's JJ
/// workspace lock; `held` receives how long it was held.
pub(crate) fn locked_abandon(
    main_root: &Path,
    listed: &BTreeSet<String>,
    workspaces: &[Workspace],
    guard: &Guard,
    held: &mut Duration,
    run: impl FnOnce() -> Result<(), String>,
) -> Result<Abandon, String> {
    let lock = {
        let _span = crate::phase_telemetry::span("jj_op_history_lock_wait");
        crate::jj_workspace_lock::acquire(
            main_root,
            "operation-history trim",
            crate::jj_workspace_lock::Patience::Total(WORKSPACE_LOCK_WAIT),
        )
    };
    let Ok(lock) = lock else {
        return Ok(Abandon::Refused("workspace_lock_busy"));
    };
    let held_since = Instant::now();
    let repo = main_root.join(".jj").join("repo");
    let abandoned = guarded_abandon(&repo, listed, workspaces, guard, SystemTime::now(), run);
    drop(lock);
    *held = held_since.elapsed();
    crate::phase_telemetry::add("jj_op_history_lock_held", *held);
    abandoned
}
