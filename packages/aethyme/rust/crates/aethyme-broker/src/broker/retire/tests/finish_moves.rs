//! Checkouts moved to the trash by a finish.

use super::*;

/// `finish` moves the checkout it proved clean into the trash in one
/// rename (no `git worktree remove`), and the deleter removes it later.
#[test]
fn finish_moves_a_proven_checkout_into_the_trash() {
    let (_owner, _storage, mut broker) = fixture();
    let session = broker.start_worktree("finish into trash", None).unwrap();
    let worktree = PathBuf::from(&session.worktree_path);
    let recorder = crate::phase_telemetry::Recorder::default();

    let report = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        broker.finish(session.id).unwrap()
    };

    assert!(report.cleanup.completed, "{report:#?}");
    assert!(!worktree.exists(), "the checkout left the pool");
    let counts = recorder.totals().1;
    assert_eq!(
        counts.get("finish_retire_trashed").copied(),
        Some(1),
        "{counts:#?}"
    );
    assert_eq!(
        counts.get("finish_retire_git_fallback"),
        None,
        "{counts:#?}"
    );
    assert_eq!(broker.finish_keep(session.id), None);
}

/// A checkout `finish` keeps records why on the session, with its
/// counter.
#[test]
fn finish_records_why_it_kept_a_checkout() {
    let (_owner, _storage, mut broker) = fixture();
    let session = broker.start_worktree("finish keeps", None).unwrap();
    let recorder = crate::phase_telemetry::Recorder::default();

    let report = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        broker
            .finish_with_options(
                session.id,
                crate::FinishOptions {
                    keep_worktree: true,
                },
            )
            .unwrap()
    };

    assert!(report.closed, "{report:#?}");
    assert!(PathBuf::from(&session.worktree_path).exists());
    assert_eq!(
        broker.finish_keep(session.id).map(|keep| keep.reason),
        Some("keep_worktree".to_string())
    );
    assert_eq!(
        recorder
            .totals()
            .1
            .get("finish_retire_kept_keep_worktree")
            .copied(),
        Some(1)
    );
}

/// At `finish`, the session's recorded holder is the agent finishing
/// it: that agent does not keep the checkout it is leaving (0.8.122
/// refused 3 of 3 as `holder_alive`). Any other live holder still does.
#[test]
fn the_finishing_agent_is_not_a_holder_that_keeps_its_checkout() {
    let Some(table) = crate::session_holder::ProcessTable::snapshot() else {
        return;
    };
    let Some(me) = table.process(i64::from(std::process::id())) else {
        return;
    };
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed_with_dependencies(&mut broker, "finishing holder");
    broker
        .store()
        .append_event(
            crate::events::SESSION_HOLDER_BOUND,
            Some(session.id),
            Some(&crate::events::session_holder_bound_payload(
                &me, "fixture", None,
            )),
        )
        .unwrap();

    let other = crate::session_holder::AgentProcess {
        pid: me.pid,
        started: format!("{} (another start)", me.started),
        command: me.command.clone(),
    };
    let kept = broker.strip_checkout_at_finish_as(session.id, Some(&other));
    assert!(
        kept.as_ref()
            .is_err_and(|error| error.contains("holder_alive")),
        "{kept:?}"
    );
    assert!(worktree.join("node_modules").exists());

    let stripped = broker.strip_checkout_at_finish_as(session.id, Some(&me));

    assert_eq!(stripped, Ok(2));
    assert!(!worktree.join("node_modules").exists());
}

/// `finish` falls back to Git's removal only when the move itself
/// fails. A refused preparation (here, reflog commits that cannot be
/// pinned) keeps the checkout and its Git registration.
#[test]
fn finish_keeps_the_checkout_when_the_trash_preparation_is_refused() {
    let (_owner, _storage, mut broker) = fixture();
    let session = broker.start_worktree("finish pin failure", None).unwrap();
    let worktree = PathBuf::from(&session.worktree_path);
    let recorder = crate::phase_telemetry::Recorder::default();
    PIN_FAILS_FOR_TESTS.with(|cell| cell.set(true));

    let outcome = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        broker.finish(session.id)
    };
    PIN_FAILS_FOR_TESTS.with(|cell| cell.set(false));

    let counts = recorder.totals().1;
    assert!(worktree.exists(), "the checkout was removed: {outcome:?}");
    let listed = git(broker.main_root(), &["worktree", "list", "--porcelain"]);
    assert!(
        listed.contains(&session.worktree_path),
        "the registration was removed: {listed}"
    );
    assert_eq!(
        counts.get("finish_retire_preparation_refused").copied(),
        Some(1),
        "{counts:#?} {outcome:?}"
    );
    assert_eq!(
        counts.get("finish_retire_git_fallback"),
        None,
        "{counts:#?}"
    );
    if let Ok(report) = outcome {
        assert!(!report.cleanup.completed, "{report:#?}");
    }
}
