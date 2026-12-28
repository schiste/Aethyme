//! Reading closed sessions one page at a time.

use super::*;

fn session_history_fixture(count: i64) -> (tempfile::TempDir, crate::BrokerStore) {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::BrokerStore::open(&temp.path().join("history.db")).unwrap();
    let mut conn = rusqlite::Connection::open(store.db_path()).unwrap();
    let tx = conn.transaction().unwrap();
    for id in 1..=count {
        tx.execute(
            "INSERT INTO sessions (id, worktree_path, branch, origin, status,
                 cleanup_state, created_at, updated_at, last_activity_at)
                 VALUES (?1, ?2, 'fixture', 'spawned', 'cleaned', 'closed', 1, 1, 1)",
            rusqlite::params![id, format!("/synthetic/history/{id}")],
        )
        .unwrap();
    }
    tx.commit().unwrap();
    (temp, store)
}

#[test]
fn session_history_pages_resume_wrap_and_scope_without_duplicates() {
    let (_temp, store) = session_history_fixture(1799);
    for cursor in [0, 3, 32, 1759, 1799, 9999] {
        let mut pages = ClosedSessionPages::new(cursor, None);
        let mut actual = Vec::new();
        loop {
            let page = pages.next_page(&store).unwrap();
            assert!(page.len() <= 32);
            if page.is_empty() {
                break;
            }
            actual.extend(page.into_iter().map(|session| session.id));
        }
        let expected = (1..=1799)
            .filter(|id| *id > cursor)
            .chain((1..=1799).filter(|id| *id <= cursor))
            .collect::<Vec<_>>();
        assert_eq!(actual, expected, "cursor {cursor}");
        assert!(pages.next_page(&store).unwrap().is_empty());
    }
    let mut scoped = ClosedSessionPages::new(0, Some(1759));
    assert_eq!(
        scoped
            .next_page(&store)
            .unwrap()
            .iter()
            .map(|s| s.id)
            .collect::<Vec<_>>(),
        vec![1759]
    );
    assert!(scoped.next_page(&store).unwrap().is_empty());
    assert!(
        ClosedSessionPages::new(0, Some(9999))
            .next_page(&store)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn session_history_expired_sweep_retains_off_page_recovery_authority() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(root, &["add", "README.md"]);
    git(root, &["commit", "-qm", "fixture"]);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nartifact_sweep_budget_ms = 0\n",
    )
    .unwrap();
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(root).unwrap();
    let mut conn = rusqlite::Connection::open(broker.store().db_path()).unwrap();
    let remembered_root = root.join("remembered-closed-worktree");
    let remembered = remembered_root.join("target");
    std::fs::create_dir_all(&remembered).unwrap();
    std::fs::write(remembered.join("preserve"), b"recovery evidence").unwrap();
    let tx = conn.transaction().unwrap();
    for id in 1..=1799 {
        let path = if id == 1500 {
            remembered_root.clone()
        } else {
            root.join(format!("absent-{id}"))
        };
        tx.execute(
            "INSERT INTO sessions (id, worktree_path, branch, origin, status,
                 cleanup_state, created_at, updated_at, last_activity_at)
                 VALUES (?1, ?2, 'fixture', 'spawned', 'cleaned', 'closed', 1, 1, 1)",
            rusqlite::params![id, path.to_string_lossy()],
        )
        .unwrap();
    }
    tx.execute(
        "UPDATE sessions SET repository_schema = -1 WHERE id = 33",
        [],
    )
    .unwrap();
    tx.commit().unwrap();
    assert!(
        broker
            .artifact_sweep_budget_roots(ArtifactSweepScope::AutomaticContinuation)
            .contains(&remembered_root),
        "pressure roots must not decode unrelated session metadata"
    );
    let remembered_key = remembered.to_string_lossy().into_owned();
    broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_INTERRUPTED_KEY, &remembered_key)
        .unwrap();
    let policy = RetentionPolicy {
        artifact_sweep_budget_ms: 5000,
        ..Default::default()
    };
    let expired = Instant::now() - Duration::from_millis(1);
    let (outcome, _) = broker
        .sweep_artifacts_autonomously_with_test_deadlines(
            &policy,
            ArtifactSweepScope::AutomaticContinuation,
            expired,
            expired,
        )
        .expect("expired sweep must not decode the second history page");
    assert!(!outcome.complete);
    assert_eq!(
        broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_CURSOR_KEY)
            .unwrap()
            .as_deref(),
        Some("1")
    );
    assert_eq!(
        decode_interrupted_paths(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
                .unwrap()
                .as_deref()
        )
        .unwrap(),
        vec![remembered_key]
    );
    assert_eq!(
        std::fs::read(remembered.join("preserve")).unwrap(),
        b"recovery evidence"
    );
}

#[test]
fn session_history_lap_does_not_chase_newly_closed_tail_rows() {
    let (_temp, store) = session_history_fixture(64);
    let conn = rusqlite::Connection::open(store.db_path()).unwrap();
    let mut pages = ClosedSessionPages::new(3, None);
    let mut actual = pages
        .next_page(&store)
        .unwrap()
        .into_iter()
        .map(|s| s.id)
        .collect::<Vec<_>>();
    assert_eq!(actual, (4..=35).collect::<Vec<_>>());
    conn.execute(
        "INSERT INTO sessions (id, worktree_path, branch, origin, status,
             cleanup_state, created_at, updated_at, last_activity_at)
             VALUES (65, '/synthetic/history/65', 'fixture', 'spawned', 'cleaned', 'closed', 1, 1, 1)", [],
    ).unwrap();
    loop {
        let page = pages.next_page(&store).unwrap();
        if page.is_empty() {
            break;
        }
        actual.extend(page.into_iter().map(|s| s.id));
    }
    assert_eq!(actual, (4..=64).chain(1..=3).collect::<Vec<_>>());
    assert_eq!(
        ClosedSessionPages::new(64, None)
            .next_page(&store)
            .unwrap()
            .first()
            .unwrap()
            .id,
        65
    );
}

#[test]
fn session_history_first_page_does_not_decode_later_rows() {
    let (_temp, store) = session_history_fixture(1799);
    let conn = rusqlite::Connection::open(store.db_path()).unwrap();
    conn.execute(
        "UPDATE sessions SET repository_schema = -1 WHERE id = 33",
        [],
    )
    .unwrap();
    let mut pages = ClosedSessionPages::new(0, None);
    let first = pages
        .next_page(&store)
        .expect("later history must not be decoded eagerly");
    assert_eq!(first.len(), 32);
    assert_eq!(first.first().unwrap().id, 1);
    assert_eq!(first.last().unwrap().id, 32);
    assert!(
        pages.next_page(&store).is_err(),
        "the malformed second page is not silently ignored"
    );
}

#[test]
fn session_history_protection_includes_live_and_off_page_roots() {
    let (_temp, store) = session_history_fixture(1799);
    let conn = rusqlite::Connection::open(store.db_path()).unwrap();
    conn.execute(
        "UPDATE sessions SET status = 'active', cleanup_state = 'open' WHERE id > 1600",
        [],
    )
    .unwrap();
    assert_eq!(store.live_session_worktrees().unwrap().len(), 199);
    assert!(
        store
            .live_session_worktrees()
            .unwrap()
            .contains(&(1799, "/synthetic/history/1799".to_owned()))
    );
    let roots = store.session_worktree_paths().unwrap();
    assert_eq!(roots.len(), 1799);
    assert!(roots.contains(&"/synthetic/history/1500".to_owned()));
    let mut pages = ClosedSessionPages::new(1599, None);
    assert_eq!(
        pages
            .next_page(&store)
            .unwrap()
            .iter()
            .map(|s| s.id)
            .collect::<Vec<_>>(),
        vec![1600]
    );
    assert_eq!(pages.next_page(&store).unwrap().first().unwrap().id, 1);
}

#[test]
fn session_history_contract_backfill_selects_only_pending_live_rows() {
    let (_temp, store) = session_history_fixture(100);
    let conn = rusqlite::Connection::open(store.db_path()).unwrap();
    conn.execute(
        "UPDATE sessions SET status = 'active', cleanup_state = 'open' WHERE id IN (1, 99, 100)",
        [],
    )
    .unwrap();
    conn.execute("UPDATE sessions SET deployment_state_digest = 'recorded', aethyme_version = 'fixture' WHERE id IN (1, 100)", []).unwrap();
    assert_eq!(
        store
            .sessions_missing_repository_contract()
            .unwrap()
            .iter()
            .map(|s| s.id)
            .collect::<Vec<_>>(),
        vec![99]
    );
    conn.execute(
        "UPDATE sessions SET deployment_state_digest = NULL WHERE id = 100",
        [],
    )
    .unwrap();
    assert_eq!(
        store
            .sessions_missing_repository_contract()
            .unwrap()
            .iter()
            .map(|s| s.id)
            .collect::<Vec<_>>(),
        vec![99, 100]
    );
}
