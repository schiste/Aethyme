//! Recording the outcome and how to recover.

use super::*;

/// Record the outcome in the main-checkout sync state, so `status` reads the
/// checkout as current.
pub(super) fn record_outcome(main_root: &Path, inspection: &Inspection) {
    let database_exists = crate::broker_db_path(main_root).is_ok_and(|db| db.exists());
    if !database_exists {
        return;
    }
    let Ok(store) = crate::BrokerStore::open_in_repo(main_root) else {
        return;
    };
    let attempt = Attempt {
        outcome: SyncOutcome::Advanced {
            from: inspection.head.clone(),
            to: inspection.upstream_commit.clone(),
            commits: inspection.behind,
            remaining: None,
        },
        observed: Observed {
            branch: Some(inspection.branch.clone()),
            upstream_ref: Some(inspection.upstream_ref.clone()),
            head: Some(inspection.upstream_commit.clone()),
            upstream_head: Some(inspection.upstream_commit.clone()),
            behind: Some(0),
            ahead: Some(0),
            local_changes: Some(0),
            broker_paths_ignored: None,
            blocking_session_id: None,
        },
        overlap_check: None,
        fast_forward: None,
    };
    let state = apply_attempt(
        load_state(&store).unwrap_or_default(),
        &attempt,
        "broker.main-checkout.rescue",
        crate::clock::epoch_ms(),
    );
    save_state(&store, &state);
}

/// How to get anything back, and the push command the rescue never runs.
pub(super) fn recovery_commands(
    main_root: &Path,
    inspection: &Inspection,
    bundle: &Path,
) -> Vec<String> {
    let root = crate::broker::shell_quote(&main_root.to_string_lossy());
    let rescue = crate::broker::shell_quote(&inspection.name);
    let head = &inspection.head;
    let mut commands = vec![
        format!("git -C {root} checkout {rescue} -- <path>   # restore one saved file"),
        format!(
            "git -C {root} diff --binary {head} {rescue} | git -C {root} apply --3way   # restore every saved file change onto the current checkout"
        ),
    ];
    if inspection.ahead > 0 {
        commands.push(format!(
            "git -C {root} cherry-pick {}..{head}   # replay the saved local commits",
            inspection.upstream_commit
        ));
    }
    commands.push(format!(
        "git -C {root} log --stat {}..{rescue}   # see everything the rescue holds",
        inspection.upstream_commit
    ));
    commands.push(format!(
        "git -C <other clone> fetch {} '{}:{}'   # bundle copy; the clone needs {}",
        crate::broker::shell_quote(&bundle.to_string_lossy()),
        inspection.name,
        inspection.name,
        inspection.upstream_commit
    ));
    commands.push(format!(
        "git -C {root} push origin {rescue}   # not run: publish the rescue branch yourself if you want a remote copy"
    ));
    commands
}
