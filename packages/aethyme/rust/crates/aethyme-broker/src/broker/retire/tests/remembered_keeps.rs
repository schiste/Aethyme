//! Keeps remembered between runs.

use super::*;

/// A folder is remembered as absent only on ENOENT with its pool
/// listable: in a pool that cannot be listed (an unmounted or
/// unreachable volume reads the same) an absent folder is not
/// remembered, and an unreadable one is `checkout_unreadable`. A
/// remembered folder seen again in its pool's listing is judged again
/// and the memory dropped.
#[test]
fn only_a_proven_absent_folder_is_remembered_and_seeing_it_again_drops_it() {
    use std::os::unix::fs::PermissionsExt;
    let (owner, _storage, mut broker) = fixture();
    let (gone, gone_worktree) = closed(&mut broker, "absent folder", |_| {});
    let (hidden, _) = closed(&mut broker, "pool not listable", |_| {});
    let (unreadable, _) = closed(&mut broker, "pool not searchable", |_| {});
    // Search but no read permission: the folder's absence is ENOENT, but
    // the pool cannot be listed.
    let search_only = owner.path().join("search-only-pool");
    std::fs::create_dir_all(&search_only).unwrap();
    // Neither: nothing in it can be read.
    let locked = owner.path().join("locked-pool");
    std::fs::create_dir_all(&locked).unwrap();
    for (session, path) in [
        (&hidden, search_only.join("checkout")),
        (&unreadable, locked.join("checkout")),
    ] {
        broker
            .store()
            .connection()
            .execute(
                "UPDATE sessions SET worktree_path = ?1 WHERE id = ?2",
                rusqlite::params![path.to_string_lossy(), session.id],
            )
            .unwrap();
    }
    std::fs::set_permissions(&search_only, std::fs::Permissions::from_mode(0o100)).unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();

    let first = strip_pass(&broker);
    std::fs::set_permissions(&search_only, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();

    assert_eq!(
        first.refused.get("checkout_missing"),
        Some(&1),
        "{first:#?}"
    );
    assert_eq!(
        first.refused.get("checkout_unreadable"),
        Some(&1),
        "{first:#?}"
    );
    let absent: std::collections::BTreeMap<i64, i64> =
        broker.meta_json(crate::broker::strip::CHECKOUT_STRIP_ABSENT_KEY);
    assert!(absent.is_empty(), "{absent:?}");

    // Remembered as absent, then the folder shows up again.
    let closed_at = broker
        .store_ref()
        .session(gone.id)
        .unwrap()
        .closed_at
        .unwrap_or(0);
    broker
        .update_meta_json(
            crate::broker::strip::CHECKOUT_STRIP_ABSENT_KEY,
            |stored: &mut std::collections::BTreeMap<i64, i64>| {
                stored.insert(gone.id, closed_at);
            },
        )
        .unwrap();
    broker
        .update_meta_json(
            crate::broker::strip::CHECKOUT_STRIP_DONE_KEY,
            |stored: &mut std::collections::BTreeMap<i64, i64>| {
                stored.remove(&gone.id);
            },
        )
        .unwrap();
    assert!(gone_worktree.is_dir());

    let again = strip_pass(&broker);

    assert!(again.checkouts_examined >= 1, "{again:#?}");
    let absent: std::collections::BTreeMap<i64, i64> =
        broker.meta_json(crate::broker::strip::CHECKOUT_STRIP_ABSENT_KEY);
    assert!(!absent.contains_key(&gone.id), "{absent:?}");
}

/// A compare-and-set update that loses every try names itself
/// `cas_exhausted`, and a refused write `store_error`; a free key
/// updates.
#[test]
fn a_meta_update_names_why_it_failed() {
    let (_owner, _storage, broker) = fixture();
    let store = broker.store_ref();
    let key = "test.contended";
    store.meta_set(key, "0").unwrap();
    let mut tries = 0_u32;
    let lost = update_store_meta_json_classified(store, key, |value: &mut u32| {
        // Another writer gets in on every try, between read and write.
        tries += 1;
        store.meta_set(key, &(tries + 100).to_string()).unwrap();
        *value += 1;
    });
    assert_eq!(tries, 32);
    let lost = lost.unwrap_err();
    assert!(matches!(lost, MetaUpdateFailure::CasExhausted(_)), "{lost}");
    assert_eq!(lost.cause(), "cas_exhausted");
    assert_eq!(MetaUpdateFailure::Store("x".into()).cause(), "store_error");
    update_store_meta_json_classified(store, key, |value: &mut u32| *value += 1).unwrap();
    assert_eq!(store.meta_get(key).unwrap().as_deref(), Some("133"));
}

/// Overwrite the remembered keep of `session` as an earlier binary (or
/// the current one) would have recorded it for its checkout as it is.
fn plant_keep(
    broker: &crate::Broker,
    session: &crate::Session,
    reason: &str,
    version: u32,
    at_ms: i64,
    attempts: u32,
) {
    let key = checkout_keep_key(Path::new(&session.worktree_path)).unwrap();
    let reason = reason.to_string();
    broker
        .update_meta_json(
            CHECKOUT_RETIREMENT_KEEPS_KEY,
            |keeps: &mut std::collections::BTreeMap<i64, RetireKeep>| {
                keeps.insert(
                    session.id,
                    RetireKeep {
                        key: key.clone(),
                        reason: reason.clone(),
                        at_ms,
                        attempts,
                        out_of_time: false,
                        detail: Some(
                            "artifact-use markers are unresolved (--force does not override this)"
                                .into(),
                        ),
                        version,
                    },
                );
            },
        )
        .unwrap();
}

/// A keep recorded before phase 2 (no version) or for a reason the
/// decision no longer produces is discarded, not replayed: the checkout
/// is judged afresh by the current decision and goes, whatever its
/// attempts and however fresh the record.
#[test]
fn a_keep_of_an_older_decision_is_discarded_and_the_checkout_judged_afresh() {
    let (_owner, _storage, mut broker) = fixture();
    let (old, old_worktree) = closed(&mut broker, "old version", |_| {});
    let (obsolete, obsolete_worktree) = closed(&mut broker, "obsolete reason", |_| {});
    let now = crate::clock::epoch_ms();
    // No version at all (a record of 0.8.216 and before), and the exact
    // text the owner saw on Mockup.
    plant_keep(&broker, &old, "archive_cleanup_failed", 0, now, 7);
    // The current version cannot rescue an obsolete reason.
    plant_keep(
        &broker,
        &obsolete,
        "plan_refused",
        KEEP_DECISION_VERSION,
        now,
        3,
    );
    assert!(
        broker.checkout_retirement_keeps().is_empty(),
        "neither shows in `gc plan` nor owns the checkout"
    );
    assert!(broker.checkout_retirement_keep_report().is_empty());
    assert!(!broker.checkout_retirement_owns(old.id));
    let recorder = crate::phase_telemetry::Recorder::default();

    let report = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        run(&mut broker)
    };

    assert_eq!(report.keep_memo_skips, 0, "{report:#?}");
    assert_eq!(report.retired_clean, 2, "{report:#?}");
    assert!(retired_away(&old_worktree) && retired_away(&obsolete_worktree));
    let counts = recorder.totals().1;
    assert_eq!(
        counts
            .get("checkout_retirement_keep_discarded_obsolete")
            .copied(),
        Some(2),
        "{counts:?}"
    );
    // The stored record is gone too, not merely hidden.
    let stored: std::collections::BTreeMap<i64, RetireKeep> =
        broker.meta_json(CHECKOUT_RETIREMENT_KEEPS_KEY);
    assert!(stored.is_empty(), "{stored:?}");
}

/// A keep of the current decision still holds its checkout until the
/// back-off ends, and is judged again after it.
#[test]
fn a_current_keep_is_honoured_with_its_backoff() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "current keep", |_| {});
    let now = crate::clock::epoch_ms();
    plant_keep(
        &broker,
        &session,
        "snapshot_failed",
        KEEP_DECISION_VERSION,
        now,
        1,
    );
    let recorder = crate::phase_telemetry::Recorder::default();

    let held = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        run(&mut broker)
    };

    assert_eq!(held.keep_memo_skips, 1, "{held:#?}");
    assert_eq!(held.examined, 0, "{held:#?}");
    assert!(worktree.exists());
    assert!(broker.checkout_retirement_keeps().contains_key(&session.id));
    assert_eq!(
        recorder
            .totals()
            .1
            .get("checkout_retirement_keep_discarded_obsolete"),
        None
    );

    // The first back-off (an hour) has passed: judged again, and gone.
    plant_keep(
        &broker,
        &session,
        "snapshot_failed",
        KEEP_DECISION_VERSION,
        now - 2 * 3_600_000,
        1,
    );
    let again = run(&mut broker);
    assert_eq!(again.keep_memo_skips, 0, "{again:#?}");
    assert_eq!(again.retired_clean, 1, "{again:#?}");
    assert!(retired_away(&worktree));
}

/// Every keep the lane records carries the decision version; a record
/// without the field reads as version 0, and an orphan keep (no longer
/// produced) is obsolete.
#[test]
fn a_recorded_keep_carries_the_version_and_a_record_without_one_reads_as_old() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, _worktree) = closed(&mut broker, "versioned", |_| {});
    broker.remember_keep(&session, "snapshot_failed", None);
    assert_eq!(
        broker.checkout_retirement_keeps()[&session.id].version,
        KEEP_DECISION_VERSION
    );
    let unversioned: RetireKeep =
        serde_json::from_str(r#"{"key":"k","reason":"changed_stash","at_ms":1,"attempts":2}"#)
            .unwrap();
    assert_eq!(unversioned.version, 0);
    assert!(!keep_is_current(&unversioned));
    let orphan = RetireKeep {
        reason: "orphan_cleanup_refused".into(),
        version: KEEP_DECISION_VERSION,
        ..unversioned
    };
    // Nothing produces it any more: it is obsolete, not replayed.
    assert!(!keep_is_current(&orphan));
}

/// A report-only verdict does not outlive the switch: once enforcement
/// is on, a remembered `would_force` or `would_remove_dirty` keep is
/// neither honoured nor shown, is counted and removed, and the checkout
/// is judged afresh at once.
#[test]
fn report_only_keeps_are_discarded_once_enforcement_is_on() {
    let (_owner, _storage, mut broker) = fixture();
    let (forced, forced_worktree) = closed(&mut broker, "would force", |_| {});
    let (dirty, dirty_worktree) = closed(&mut broker, "would remove dirty", |_| {});
    let (other, other_worktree) = closed(&mut broker, "other keep", |_| {});
    let now = crate::clock::epoch_ms();
    for (session, reason) in [
        (&forced, "would_force"),
        (&dirty, "would_remove_dirty"),
        (&other, "snapshot_failed"),
    ] {
        plant_keep(&broker, session, reason, KEEP_DECISION_VERSION, now, 3);
    }

    // Report-only: all three still hold.
    broker
        .store_ref()
        .meta_set(crate::broker::retire_deadline::FORCE_ENABLED_KEY, "false")
        .unwrap();
    assert_eq!(broker.checkout_retirement_keeps().len(), 3);
    assert!(broker.remembered_keep_holds(&forced, now));

    // Enforcement on: the two report-only keeps are gone, the other holds.
    broker
        .store_ref()
        .meta_set(crate::broker::retire_deadline::FORCE_ENABLED_KEY, "true")
        .unwrap();
    let keeps = broker.checkout_retirement_keeps();
    assert_eq!(keeps.keys().copied().collect::<Vec<_>>(), vec![other.id]);
    assert!(!broker.remembered_keep_holds(&forced, now));
    assert!(!broker.checkout_retirement_owns(dirty.id));
    let recorder = crate::phase_telemetry::Recorder::default();

    let report = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        run(&mut broker)
    };

    assert_eq!(report.keep_memo_skips, 1, "{report:#?}");
    assert_eq!(report.retired_clean, 2, "{report:#?}");
    assert!(retired_away(&forced_worktree) && retired_away(&dirty_worktree));
    assert!(other_worktree.exists(), "an ordinary keep still holds");
    let counts = recorder.totals().1;
    assert_eq!(
        counts
            .get("checkout_retirement_keep_discarded_switch")
            .copied(),
        Some(2),
        "{counts:?}"
    );
    assert_eq!(
        counts.get("checkout_retirement_keep_discarded_obsolete"),
        None
    );
    let stored: std::collections::BTreeMap<i64, RetireKeep> =
        broker.meta_json(CHECKOUT_RETIREMENT_KEEPS_KEY);
    assert_eq!(stored.keys().copied().collect::<Vec<_>>(), vec![other.id]);
}
