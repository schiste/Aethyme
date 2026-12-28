//! The oldest-first lap: cursor, bounds and re-checks.

use super::*;

#[cfg(unix)]
fn closed_dirty_checkout(broker: &mut crate::Broker, label: &str) -> (i64, PathBuf) {
    let session = broker.start_worktree(label, None).unwrap();
    let worktree = PathBuf::from(&session.worktree_path);
    broker
        .close_abandoning_unpushed(session.id, "cursor test backlog owner")
        .unwrap();
    std::fs::write(worktree.join("cursor-dirty.txt"), "retain this checkout\n").unwrap();
    (session.id, worktree)
}

#[cfg(unix)]
#[test]
fn automatic_cleanup_retains_dirty_submodule_files_under_ignore_all_configuration() {
    for untracked in [false, true] {
        let case = if untracked { "untracked" } else { "modified" };
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().join("repository");
        let source = owner.path().join("submodule-source");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&source).unwrap();

        git(&source, &["init", "-q", "-b", "main"]);
        git(&source, &["config", "user.name", "Auto cleanup test"]);
        git(
            &source,
            &["config", "user.email", "auto-cleanup@example.invalid"],
        );
        std::fs::write(source.join("tracked.txt"), "initial child content\n").unwrap();
        git(&source, &["add", "tracked.txt"]);
        git(&source, &["commit", "-qm", "initial child commit"]);

        git(&root, &["init", "-q", "-b", "main"]);
        git(&root, &["config", "user.name", "Auto cleanup test"]);
        git(
            &root,
            &["config", "user.email", "auto-cleanup@example.invalid"],
        );
        std::fs::write(root.join(".gitignore"), "/.aethyme/\n/target/\n").unwrap();
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(&root, &["add", ".gitignore", "README.md"]);
        git(&root, &["commit", "-qm", "superproject base"]);
        let source_path = source.to_str().unwrap();
        git(
            &root,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                "--quiet",
                source_path,
                "sub",
            ],
        );
        git(
            &root,
            &["config", "-f", ".gitmodules", "submodule.sub.ignore", "all"],
        );
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-qm", "add child submodule"]);
        git(&root, &["config", "diff.ignoreSubmodules", "all"]);
        git(&root, &["config", "submodule.sub.ignore", "all"]);
        git(&root, &["remote", "add", "origin", "."]);
        git(
            &root,
            &["fetch", "-q", "origin", "main:refs/remotes/origin/main"],
        );
        git(&root, &["remote", "set-head", "origin", "main"]);

        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(
            root.join(".aethyme/config.toml"),
            "[cleanup]\nauto_remove = true\n",
        )
        .unwrap();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nclosed_worktrees_days = 1\nclosed_worktree_grace_hours = 0\nauto_cleanup_worktrees_on_finish = false\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 0\nartifact_sweep_interval_hours = 1\n",
        )
        .unwrap();

        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&root).unwrap();
        let session = broker
            .start_worktree("dirty child submodule", None)
            .unwrap();
        let worktree = Path::new(&session.worktree_path);
        assert_eq!(
            GitRepo::discover(worktree).unwrap().head_commit().unwrap(),
            GitRepo::discover(&root).unwrap().head_commit().unwrap(),
            "the superproject commit is already the parent checkout HEAD"
        );
        git(
            worktree,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "update",
                "--init",
                "--quiet",
                "--",
                "sub",
            ],
        );
        broker
            .close_abandoning_unpushed(session.id, "automatic cleanup regression")
            .unwrap();

        let child = worktree.join("sub");
        let dirty_path = if untracked {
            let path = child.join("new.txt");
            std::fs::write(&path, "new child content\n").unwrap();
            path
        } else {
            let path = child.join("tracked.txt");
            std::fs::write(&path, "changed child content\n").unwrap();
            path
        };

        let expected_path = worktree.to_string_lossy().into_owned();
        let report = broker.auto_remove_disposable_checkouts(None).unwrap();
        assert!(report.removed.is_empty(), "{case}");
        assert!(
            report.kept.iter().any(|kept| {
                kept.worktree == expected_path
                    && kept.reason.contains("uncommitted or untracked path(s)")
            }),
            "{case}: {:?}",
            report.kept
        );
        assert!(worktree.is_dir(), "{case} worktree was removed");
        assert!(dirty_path.is_file(), "{case} child data was removed");
    }
}

#[cfg(unix)]
#[test]
fn planner_resumes_wraps_and_rechecks_changed_checkout_eligibility() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("repository");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["config", "user.name", "Auto cleanup test"]);
    git(
        &root,
        &["config", "user.email", "auto-cleanup@example.invalid"],
    );
    std::fs::write(root.join(".gitignore"), "/.aethyme/\n/target/\n").unwrap();
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(&root, &["add", ".gitignore", "README.md"]);
    git(&root, &["commit", "-qm", "fixture"]);
    git(&root, &["remote", "add", "origin", "."]);
    git(
        &root,
        &["fetch", "-q", "origin", "main:refs/remotes/origin/main"],
    );
    git(&root, &["remote", "set-head", "origin", "main"]);

    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    std::fs::write(
        root.join(".aethyme/config.toml"),
        "[cleanup]\nauto_remove = true\n",
    )
    .unwrap();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nclosed_worktrees_days = 1\nclosed_worktree_grace_hours = 0\nauto_cleanup_worktrees_on_finish = false\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 0\nartifact_sweep_interval_hours = 1\n",
    )
    .unwrap();

    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(&root).unwrap();
    let (first_id, first_path) = closed_dirty_checkout(&mut broker, "cursor first candidate");
    let (second_id, second_path) = closed_dirty_checkout(&mut broker, "cursor second candidate");
    assert!(first_id < second_id);
    assert!(first_path.is_dir());
    assert!(second_path.is_dir());
    for session_id in [first_id, second_id] {
        assert!(
            broker
                .store()
                .spawned_worktree_instance_witness(session_id)
                .unwrap()
                .is_some(),
            "Unix fixture sessions must carry valid spawn-time worktree witnesses"
        );
    }

    let alias_path = root.join("first-checkout-alias");
    std::os::unix::fs::symlink(&first_path, &alias_path).unwrap();
    let first_record = broker.store().session(first_id).unwrap();
    let mut aliased_second_record = broker.store().session(second_id).unwrap();
    aliased_second_record.worktree_path = alias_path.to_string_lossy().into_owned();
    let groups =
        group_closed_checkout_sessions(vec![first_record, aliased_second_record], None).unwrap();
    assert_eq!(groups.len(), 1, "canonical aliases share a complete group");
    let mut grouped_ids = groups[0]
        .sessions
        .iter()
        .map(|session| session.id)
        .collect::<Vec<_>>();
    grouped_ids.sort_unstable();
    assert_eq!(
        grouped_ids,
        vec![first_id, second_id],
        "all retained rows in a canonical alias cohort stay together"
    );

    let seed = AutoCleanupCursor {
        version: AUTO_CLEANUP_CURSOR_VERSION,
        cohort_generation: 1,
        after_session_id: first_id,
        high_water_session_id: second_id,
    };
    let seed_json = serde_json::to_string(&seed).unwrap();
    broker
        .store()
        .meta_set(AUTO_CLEANUP_CURSOR_KEY, &seed_json)
        .unwrap();

    let expired_deadline = Instant::now() - Duration::from_millis(1);
    let expired_pass = broker.auto_cleanup_plan(Some(expired_deadline)).unwrap();
    assert!(expired_pass.selected_worktrees().is_empty());
    assert!(expired_pass.report.kept.is_empty());
    assert_eq!(expired_pass.report.deferred, 1);
    assert_eq!(
        broker
            .store()
            .meta_get(AUTO_CLEANUP_CURSOR_KEY)
            .unwrap()
            .as_deref(),
        Some(seed_json.as_str()),
        "an incomplete discovery pass does not advance the cursor"
    );

    let mut inspected_groups = Vec::new();
    let inspected_pass = broker
        .auto_cleanup_plan_with_group_inspector(None, |_, group, _, _, _| {
            inspected_groups.push(
                group
                    .sessions
                    .iter()
                    .map(|session| session.id)
                    .collect::<Vec<_>>(),
            );
            Ok(AutoCleanupGroupInspection::Kept(AutoKeptCheckout {
                worktree: group.worktree.to_string_lossy().into_owned(),
                sessions: group.sessions.iter().map(|session| session.id).collect(),
                reason: "injected planner inspection".into(),
                ..Default::default()
            }))
        })
        .unwrap();
    assert_eq!(
        inspected_groups,
        vec![vec![second_id]],
        "only the cursor-selected group receives per-group proof work"
    );
    assert_eq!(inspected_pass.report.deferred, 0);
    let persisted = broker
        .store()
        .meta_get(AUTO_CLEANUP_CURSOR_KEY)
        .unwrap()
        .unwrap();
    assert_eq!(
        decode_auto_cleanup_cursor(Some(&persisted)).after_session_id,
        second_id,
        "the selected group is checkpointed after its inspection"
    );
    broker
        .store()
        .meta_set(AUTO_CLEANUP_CURSOR_KEY, &seed_json)
        .unwrap();

    let first_pass = broker.auto_cleanup_plan(None).unwrap();
    assert_eq!(
        first_pass
            .report
            .kept
            .iter()
            .map(|kept| kept.sessions.clone())
            .collect::<Vec<_>>(),
        vec![vec![second_id]],
        "the persisted cursor resumes after the first candidate"
    );

    let wrapped_pass = broker.auto_cleanup_plan(None).unwrap();
    let mut wrapped_ids = wrapped_pass
        .report
        .kept
        .iter()
        .flat_map(|kept| kept.sessions.iter().copied())
        .collect::<Vec<_>>();
    wrapped_ids.sort_unstable();
    assert_eq!(
        wrapped_ids,
        vec![first_id, second_id],
        "finishing a lap wraps around and revisits earlier candidates"
    );

    std::fs::remove_file(first_path.join("cursor-dirty.txt")).unwrap();
    let changed_eligibility_pass = broker.auto_cleanup_plan(None).unwrap();
    let selected = changed_eligibility_pass.selected_worktrees();
    assert!(
        selected.contains(&first_path.to_string_lossy().into_owned()),
        "a candidate that becomes clean is checked again on a later lap"
    );
    assert!(
        !selected.contains(&second_path.to_string_lossy().into_owned()),
        "the still-dirty candidate remains protected"
    );

    let (third_id, _) = closed_dirty_checkout(&mut broker, "cursor third candidate");
    assert!(second_id < third_id);
    let deferred_cursor = AutoCleanupCursor {
        version: AUTO_CLEANUP_CURSOR_VERSION,
        cohort_generation: 1,
        after_session_id: first_id,
        high_water_session_id: third_id,
    };
    let deferred_cursor_json = serde_json::to_string(&deferred_cursor).unwrap();
    broker
        .store()
        .meta_set(AUTO_CLEANUP_CURSOR_KEY, &deferred_cursor_json)
        .unwrap();

    let mut deferred_inspections = Vec::new();
    let deferred_pass = broker
        .auto_cleanup_plan_with_group_inspector(None, |_, group, _, _, _| {
            let session_id = group.sessions[0].id;
            deferred_inspections.push(session_id);
            if session_id == second_id {
                Ok(AutoCleanupGroupInspection::Deferred)
            } else {
                Ok(AutoCleanupGroupInspection::Kept(AutoKeptCheckout {
                    worktree: group.worktree.to_string_lossy().into_owned(),
                    sessions: vec![session_id],
                    reason: "injected resumed inspection".into(),
                    ..Default::default()
                }))
            }
        })
        .unwrap();
    assert_eq!(deferred_inspections, vec![second_id]);
    assert_eq!(deferred_pass.report.deferred, 2);
    let checkpoint = broker
        .store()
        .meta_get(AUTO_CLEANUP_CURSOR_KEY)
        .unwrap()
        .unwrap();
    assert_eq!(
        decode_auto_cleanup_cursor(Some(&checkpoint)).after_session_id,
        second_id,
        "a deferred selected group is checkpointed before the tranche stops"
    );

    let mut resumed_inspections = Vec::new();
    let resumed_pass = broker
        .auto_cleanup_plan_with_group_inspector(None, |_, group, _, _, _| {
            let session_id = group.sessions[0].id;
            resumed_inspections.push(session_id);
            Ok(AutoCleanupGroupInspection::Kept(AutoKeptCheckout {
                worktree: group.worktree.to_string_lossy().into_owned(),
                sessions: vec![session_id],
                reason: "injected resumed inspection".into(),
                ..Default::default()
            }))
        })
        .unwrap();
    assert_eq!(
        resumed_inspections,
        vec![third_id],
        "a fresh pass resumes at the next uninspected complete group"
    );
    assert_eq!(resumed_pass.report.deferred, 0);

    broker
        .store()
        .set_session_status(first_id, crate::types::SessionStatus::Active, None)
        .unwrap();
    let reactivated_pass = broker.auto_cleanup_plan(None).unwrap();
    assert!(
        !reactivated_pass
            .selected_worktrees()
            .contains(&first_path.to_string_lossy().into_owned()),
        "a reactivated live owner makes its previously closed checkout ineligible"
    );
    assert!(
        first_path.is_dir(),
        "reactivation must preserve the checkout"
    );
}

#[test]
fn cleanup_cursor_bounds_laps_and_revisits_new_arrivals() {
    let mut cursor = AutoCleanupCursor::default();
    let mut first_lap = vec![1_i64, 2, 3];
    let range = auto_cleanup_lap_range(&mut first_lap, &mut cursor, |id| *id);
    assert_eq!(&first_lap[range], &[1, 2, 3]);
    assert_eq!(cursor.high_water_session_id, 3);

    cursor.after_session_id = 2;
    let mut with_arrivals = vec![1_i64, 2, 3, 4, 5];
    let range = auto_cleanup_lap_range(&mut with_arrivals, &mut cursor, |id| *id);
    assert_eq!(&with_arrivals[range], &[3]);
    assert_eq!(cursor.high_water_session_id, 3);

    // Once the lap reaches its captured high-water mark, later IDs join
    // the next lap instead of extending this one.
    cursor.after_session_id = 3;
    let mut next_lap = vec![1_i64, 2, 3, 4, 5];
    let range = auto_cleanup_lap_range(&mut next_lap, &mut cursor, |id| *id);
    assert_eq!(&next_lap[range], &[1, 2, 3, 4, 5]);
    assert_eq!(cursor.after_session_id, 0);
    assert_eq!(cursor.high_water_session_id, 5);
}

#[test]
fn unknown_cleanup_cursor_version_resets_scheduling_state() {
    let cursor = decode_auto_cleanup_cursor(Some(
        r#"{"version":9,"after_session_id":7,"high_water_session_id":12}"#,
    ));
    assert_eq!(cursor, AutoCleanupCursor::default());
}

/// However many priority candidates wait, the lap judges every other
/// group of a pass: here each judgment takes 200 ms of a 900 ms pass and
/// ten merged checkouts wait, and the lap's oldest group is still judged.
#[cfg(unix)]
#[test]
fn the_lap_judges_in_every_pass_however_many_priority_groups_wait() {
    let (_owner, _storage, mut broker, sessions) = closed_priority_fixture(12);
    for (index, session) in sessions.iter().enumerate().skip(2) {
        record_merged_pull_request(&mut broker, session.id, 700 + index as i64);
    }
    let mut judged = Vec::new();
    let plan = broker
        .auto_cleanup_plan_with_group_inspector_limited(
            Some(Instant::now() + Duration::from_millis(900)),
            1,
            RemovalSelection::Steady,
            false,
            |_, group, _, _, _| {
                judged.push(group.cursor_session_id);
                std::thread::sleep(Duration::from_millis(200));
                Ok(AutoCleanupGroupInspection::Kept(AutoKeptCheckout {
                    worktree: group.worktree.to_string_lossy().into_owned(),
                    sessions: group.sessions.iter().map(|session| session.id).collect(),
                    reason: "injected slow inspection".into(),
                    ..Default::default()
                }))
            },
        )
        .unwrap();
    let lanes = plan.report.lanes.unwrap();
    assert!(
        judged.contains(&sessions[0].id),
        "the lap's oldest group was judged: {judged:?}"
    );
    assert!(
        lanes.removal_examined > lanes.removal_priority_examined,
        "{lanes:?}"
    );
    assert!(
        sessions[2..]
            .iter()
            .any(|session| judged.first() == Some(&session.id)),
        "a priority group is judged first: {judged:?}"
    );
}
