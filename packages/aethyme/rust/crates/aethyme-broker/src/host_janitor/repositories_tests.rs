//! Which repositories get a turn, in what order, and what a pass records.

use super::policy::Tier;
use super::repositories::{RepositoryReport, due, recorded, serve, served_by_own_service};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const HOUR: u64 = 60 * 60 * 1000;

#[test]
fn turns_go_to_the_longest_waiting_and_come_round_faster_under_pressure() {
    let path = |name: &str| PathBuf::from(format!("/r/{name}"));
    let all = || vec![path("a"), path("b"), path("c"), path("own")];
    let own = BTreeSet::from([path("own")]);
    let now = 100 * HOUR;
    let served = BTreeMap::from([(path("a"), now - 2 * HOUR), (path("b"), now - 7 * HOUR)]);
    assert_eq!(
        due(all(), &own, &served, Tier::Routine, now),
        vec![path("c"), path("b")],
        "never served first, then the oldest; a 2 h old turn waits"
    );
    assert_eq!(
        due(all(), &own, &served, Tier::Low, now),
        vec![path("c"), path("b"), path("a")]
    );
    let just = BTreeMap::from([(path("a"), now)]);
    assert_eq!(
        due(vec![path("a")], &own, &just, Tier::Low, now),
        Vec::<PathBuf>::new()
    );
    assert_eq!(
        due(vec![path("a")], &own, &just, Tier::Critical, now),
        vec![path("a")]
    );
    let future = BTreeMap::from([(path("a"), now + HOUR)]);
    assert_eq!(
        due(vec![path("a")], &own, &future, Tier::Routine, now),
        vec![path("a")]
    );
}

#[test]
fn only_a_service_that_passed_recently_exempts_its_repository() {
    let tmp = tempfile::tempdir().unwrap();
    let now = 100 * HOUR;
    for (uuid, finished, outcome) in [
        ("live", now - HOUR, "sweep_paused"),
        ("stalled", now - 3 * HOUR, "sweep_complete"),
        ("failing", now, "error"),
    ] {
        let dir = tmp.path().join(uuid);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("plan.json"),
            format!(r#"{{"repository":"/r/{uuid}"}}"#),
        )
        .unwrap();
        std::fs::write(
            dir.join("last-pass.json"),
            format!(r#"{{"finished_at_unix_ms":{finished},"outcome":"{outcome}"}}"#),
        )
        .unwrap();
    }
    assert_eq!(
        served_by_own_service(tmp.path(), now),
        BTreeSet::from([PathBuf::from("/r/live")])
    );
}

#[test]
fn deleted_temporary_and_linked_repositories_are_never_visited() {
    let host = tempfile::tempdir().unwrap();
    let temporary = tempfile::tempdir().unwrap();
    let repository = temporary.path().join("repo");
    std::fs::create_dir_all(repository.join(".git")).unwrap();
    // Not temporary and a real checkout or none at all, as this build has it.
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    for path in [repository.as_path(), Path::new("/gone/repo"), crate_dir] {
        crate::storage_ledger::check::register_root(
            host.path(),
            &host.path().join("pool"),
            crate::storage_ledger::RootKind::WorktreeRoot,
            Some(path),
        );
    }
    assert_eq!(
        crate::storage_ledger::check::registered_repositories(host.path()).len(),
        3
    );
    assert_eq!(recorded(host.path()), Vec::<PathBuf>::new());
}

#[test]
fn every_good_sweep_is_followed_by_a_drain_until_a_stop() {
    let turns = vec![PathBuf::from("/r/a"), PathBuf::from("/r/b")];
    let later = Instant::now() + Duration::from_secs(3600);
    let visit = |dry_run, deadline, stop_after: usize, sweep: &str| {
        let mut calls: Vec<String> = Vec::new();
        let mut asked = 0;
        let reports = serve(
            &turns,
            dry_run,
            deadline,
            &mut || {
                asked += 1;
                asked > stop_after
            },
            &mut |path, args, timeout| {
                assert!(timeout <= Duration::from_secs(300));
                calls.push(format!("{}:{}", path.display(), args[2]));
                sweep.into()
            },
        );
        (calls, reports.len())
    };
    let (calls, _) = visit(false, later, 99, "ok");
    assert_eq!(
        calls,
        ["/r/a:sweep", "/r/a:trash", "/r/b:sweep", "/r/b:trash"]
    );
    let (calls, served) = visit(false, later, 99, "timed_out");
    assert_eq!(
        (calls, served),
        (vec!["/r/a:sweep".into(), "/r/b:sweep".into()], 2),
        "a failed sweep confirmed nothing to drain"
    );
    let (calls, served) = visit(false, later, 2, "ok");
    assert_eq!(
        (calls.len(), served),
        (2, 1),
        "stopped before the second turn"
    );
    let (calls, served) = visit(true, later, 0, "ok");
    assert_eq!(
        (calls.len(), served),
        (0, 2),
        "a plan names them and runs nothing"
    );
    let (calls, served) = visit(false, Instant::now(), 99, "ok");
    assert_eq!((calls.len(), served), (0, 0), "no time left starts nothing");
}

#[test]
fn only_a_refused_drain_is_asked_again_on_the_next_tick() {
    let counts = |sweep: &str, drain: Option<&str>| {
        RepositoryReport {
            repository: PathBuf::from("/r/a"),
            sweep: sweep.into(),
            drain: drain.map(str::to_string),
            elapsed_ms: 0,
        }
        .counts()
    };
    assert!(counts("ok", Some("ok")));
    assert!(counts("ok", Some("timed_out")));
    assert!(
        counts("failed:1", None),
        "a broken sweep keeps its interval"
    );
    assert!(!counts("ok", Some("failed:1")));
}
