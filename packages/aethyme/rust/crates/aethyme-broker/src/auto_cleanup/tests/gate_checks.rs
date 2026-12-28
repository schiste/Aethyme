//! Which running gate keeps which checkout.

use super::*;

#[test]
fn a_gate_keeps_a_checkout_only_when_it_could_be_using_it() {
    use crate::gates::{GateWitnessCheckout, RunningGateWitness};

    let temporary = tempfile::tempdir().unwrap();
    let candidate_path = temporary.path().join("foo");
    let sibling_path = temporary.path().join("foo-2");
    std::fs::create_dir_all(candidate_path.join("sub")).unwrap();
    std::fs::create_dir_all(&sibling_path).unwrap();
    let candidate = ResolvedWorktreePath::resolve(&candidate_path);
    let witness = |session_id: Option<i64>, checkout: Option<&Path>| RunningGateWitness {
        evidence: "gate pidfile x.pid names running process 1".into(),
        session_id,
        checkout: checkout.map_or(GateWitnessCheckout::Unknown, |path| {
            GateWitnessCheckout::Recorded(path.to_path_buf())
        }),
    };
    let attribute = |witness: &RunningGateWitness| {
        let resolved = match &witness.checkout {
            GateWitnessCheckout::Recorded(path) => Some(ResolvedWorktreePath::resolve(path)),
            GateWitnessCheckout::Unknown => None,
        };
        attribute_gate_witness(witness, resolved.as_ref(), &candidate, &[7, 9])
    };

    assert_eq!(
        attribute(&witness(Some(9), Some(&sibling_path))),
        GateAttribution::OwnSession,
        "one of the checkout's own sessions keeps it wherever its gate runs"
    );
    assert_eq!(
        attribute(&witness(Some(8), Some(&candidate_path))),
        GateAttribution::Path
    );
    assert_eq!(
        attribute(&witness(None, Some(&candidate_path.join("sub")))),
        GateAttribution::Path
    );
    assert_eq!(
        attribute(&witness(None, Some(temporary.path()))),
        GateAttribution::Path,
        "a gate in a directory containing the checkout can walk into it"
    );
    assert_eq!(
        attribute(&witness(Some(8), Some(&sibling_path))),
        GateAttribution::Elsewhere,
        "a string prefix of another checkout is not this checkout"
    );
    assert_eq!(
        attribute(&witness(Some(8), None)),
        GateAttribution::Unknown,
        "a record naming no checkout keeps every checkout"
    );
    assert_eq!(attribute(&witness(None, None)), GateAttribution::Unknown);
    #[cfg(unix)]
    {
        let alias = temporary.path().join("alias");
        std::os::unix::fs::symlink(&candidate_path, &alias).unwrap();
        assert_eq!(
            attribute(&witness(Some(8), Some(&alias))),
            GateAttribution::Path,
            "a symlinked spelling of the checkout is still the checkout"
        );
        let canonical = std::fs::canonicalize(&candidate_path).unwrap();
        let canonical_candidate = ResolvedWorktreePath::resolve(&canonical);
        let raw = witness(Some(8), Some(&candidate_path));
        let resolved = ResolvedWorktreePath::resolve(&candidate_path);
        assert_eq!(
            attribute_gate_witness(&raw, Some(&resolved), &canonical_candidate, &[7]),
            GateAttribution::Path,
            "a /private-style alias of the candidate still matches"
        );
    }
}

#[test]
fn the_gate_check_reads_once_per_snapshot_and_keeps_on_unknown_owners() {
    use crate::gates::{GatePidRecord, encode_gate_checkout, running_dir};

    let root = tempfile::tempdir().unwrap();
    let candidate_path = root.path().join("checkout");
    let elsewhere_path = root.path().join("elsewhere");
    std::fs::create_dir_all(&candidate_path).unwrap();
    std::fs::create_dir_all(&elsewhere_path).unwrap();
    let candidate = ResolvedWorktreePath::resolve(&candidate_path);
    let run_dir = running_dir(root.path());
    std::fs::create_dir_all(&run_dir).unwrap();
    let me = std::process::id();
    let pidfile = |name: &str, checkout: Option<&Path>| {
        let checkout = checkout.map_or_else(|| "-".to_string(), encode_gate_checkout);
        std::fs::write(run_dir.join(name), format!("{me} tree {me} - - {checkout}")).unwrap();
    };

    // Only a gate in another checkout: nothing keeps the candidate.
    pidfile("41-unit.pid", Some(&elsewhere_path));
    assert!(
        GatePidRecord::parse(&std::fs::read_to_string(run_dir.join("41-unit.pid")).unwrap())
            .unwrap()
            .checkout
            .is_some()
    );
    let mut snapshot = GateWitnessSnapshot::default();
    assert_eq!(snapshot.keep_reason(root.path(), &candidate, &[7]), None);
    assert_eq!(snapshot.keep_reason(root.path(), &candidate, &[7]), None);
    assert_eq!(snapshot.stats.checks, 2);
    assert_eq!(snapshot.stats.scans, 1, "one read serves the whole pass");
    assert_eq!(snapshot.stats.gates_seen, 2);
    assert_eq!(snapshot.stats.attributed_elsewhere, 2);
    assert_eq!(snapshot.stats.attributed_here, 0);
    assert_eq!(snapshot.stats.unknown_owner, 0);

    // The checkout's own session.
    let mut snapshot = GateWitnessSnapshot::default();
    let reason = snapshot
        .keep_reason(root.path(), &candidate, &[41])
        .unwrap();
    assert!(reason.starts_with(GATE_RUNNING_OWN_SESSION), "{reason}");
    assert_eq!(gate_keep_kind(&reason), Some("own_session"));
    assert_eq!(kept_reason_code(&reason), "gate_running");

    // A gate recorded in the checkout itself.
    pidfile("42-unit.pid", Some(&candidate_path));
    let mut snapshot = GateWitnessSnapshot::default();
    let reason = snapshot.keep_reason(root.path(), &candidate, &[7]).unwrap();
    assert!(reason.starts_with(GATE_RUNNING_PATH), "{reason}");
    assert_eq!(gate_keep_kind(&reason), Some("path"));
    assert_eq!(kept_reason_code(&reason), "gate_running");
    std::fs::remove_file(run_dir.join("42-unit.pid")).unwrap();

    // A record that names no checkout, then a malformed one.
    pidfile("43-unit.pid", None);
    let mut snapshot = GateWitnessSnapshot::default();
    let reason = snapshot.keep_reason(root.path(), &candidate, &[7]).unwrap();
    assert!(reason.starts_with(GATE_RUNNING_UNKNOWN_OWNER), "{reason}");
    assert_eq!(gate_keep_kind(&reason), Some("unknown_owner"));
    assert_eq!(kept_reason_code(&reason), "gate_running");
    assert_eq!(snapshot.stats.unknown_owner, 1);
    std::fs::remove_file(run_dir.join("43-unit.pid")).unwrap();
    std::fs::write(run_dir.join("44-unit.pid"), "malformed").unwrap();
    let mut snapshot = GateWitnessSnapshot::default();
    let reason = snapshot.keep_reason(root.path(), &candidate, &[7]).unwrap();
    assert!(reason.starts_with(GATE_RUNNING_UNKNOWN_OWNER), "{reason}");
    std::fs::remove_file(run_dir.join("44-unit.pid")).unwrap();

    // An unverifiable record of the checkout's own session is unknown.
    std::fs::write(run_dir.join("7-unit.pid"), "malformed").unwrap();
    let mut snapshot = GateWitnessSnapshot::default();
    let reason = snapshot.keep_reason(root.path(), &candidate, &[7]).unwrap();
    assert!(
        reason.starts_with(GATE_RUNNING_OWN_SESSION)
            || reason.starts_with(GATE_RUNNING_UNKNOWN_OWNER),
        "{reason}"
    );
}

#[cfg(unix)]
#[test]
fn a_recorded_checkout_that_cannot_be_resolved_is_owner_unknown() {
    use crate::gates::{GateWitnessCheckout, RunningGateWitness};

    let temporary = tempfile::tempdir().unwrap();
    let candidate_path = temporary.path().join("checkout");
    std::fs::create_dir_all(&candidate_path).unwrap();
    let file = temporary.path().join("a-file");
    std::fs::write(&file, "x").unwrap();
    // A path through a regular file fails with ENOTDIR, not NotFound.
    let unresolvable = file.join("checkout");
    let witness = RunningGateWitness {
        evidence: "gate pidfile 8-unit.pid names running process 1".into(),
        session_id: Some(8),
        checkout: GateWitnessCheckout::Recorded(unresolvable.clone()),
    };
    let resolved = ResolvedWorktreePath::resolve(&unresolvable);
    assert_eq!(
        attribute_gate_witness(
            &witness,
            Some(&resolved),
            &ResolvedWorktreePath::resolve(&candidate_path),
            &[7],
        ),
        GateAttribution::Unknown
    );
}

#[cfg(unix)]
#[test]
fn the_own_session_inventory_decides_when_no_witness_does() {
    use crate::gates::running_dir;

    let root = tempfile::tempdir().unwrap();
    let candidate_path = root.path().join("checkout");
    std::fs::create_dir_all(&candidate_path).unwrap();
    let candidate = ResolvedWorktreePath::resolve(&candidate_path);
    let run_dir = running_dir(root.path());
    std::fs::create_dir_all(&run_dir).unwrap();
    // A leader that has exited, in a process group that is still alive
    // (this test's own): no witness sees it running, the strict inventory
    // does.
    let mut child = Command::new("true").spawn().unwrap();
    let dead_leader = child.id();
    child.wait().unwrap();
    // SAFETY: getpgrp takes no arguments and cannot fail.
    let group = unsafe { libc::getpgrp() };
    assert!(group > 1);
    std::fs::write(
        run_dir.join("7-unit.pid"),
        format!("{group} tree {dead_leader} - -"),
    )
    .unwrap();
    let mut snapshot = GateWitnessSnapshot::default();
    let reason = snapshot.keep_reason(root.path(), &candidate, &[7]).unwrap();
    assert!(
        reason.starts_with(&format!(
            "{GATE_RUNNING_OWN_SESSION}: session 7 is running gate unit"
        )),
        "{reason}"
    );
    assert_eq!(snapshot.stats.gates_seen, 0, "no witness decided it");
    assert_eq!(
        snapshot.keep_reason(root.path(), &candidate, &[8]),
        None,
        "another session's gate record does not keep this checkout"
    );
    std::fs::remove_file(run_dir.join("7-unit.pid")).unwrap();

    // A record of the checkout's own session the inventory cannot verify
    // (no gate name) and no witness sees running: unknown keeps.
    std::fs::write(
        run_dir.join("7-.pid"),
        format!("{dead_leader} tree {dead_leader} - -"),
    )
    .unwrap();
    let mut snapshot = GateWitnessSnapshot::default();
    let reason = snapshot.keep_reason(root.path(), &candidate, &[7]).unwrap();
    assert!(reason.starts_with(GATE_RUNNING_UNKNOWN_OWNER), "{reason}");
    assert_eq!(snapshot.stats.gates_seen, 0, "no witness decided it");
    assert_eq!(snapshot.stats.inventory_unknown, 1);
    assert_eq!(snapshot.keep_reason(root.path(), &candidate, &[8]), None);
    assert_eq!(
        snapshot.stats.inventory_unknown, 1,
        "only the checkout whose own session is unverifiable counts"
    );
}

#[cfg(unix)]
#[test]
fn a_held_owner_lock_keeps_only_the_checkout_its_line_names() {
    use crate::gates::hold_gate_owner_lock_for_tests;

    let root = tempfile::tempdir().unwrap();
    let candidate_path = root.path().join("checkout");
    let elsewhere_path = root.path().join("checkout-2");
    std::fs::create_dir_all(&candidate_path).unwrap();
    std::fs::create_dir_all(&elsewhere_path).unwrap();
    let candidate = ResolvedWorktreePath::resolve(&candidate_path);

    let held =
        hold_gate_owner_lock_for_tests(root.path(), "unit", "s41-unit", Some(&elsewhere_path));
    let mut snapshot = GateWitnessSnapshot::default();
    assert_eq!(snapshot.keep_reason(root.path(), &candidate, &[7]), None);
    assert_eq!(snapshot.stats.attributed_elsewhere, 1);
    drop(held);

    let held =
        hold_gate_owner_lock_for_tests(root.path(), "unit", "p77-unit", Some(&candidate_path));
    let mut snapshot = GateWitnessSnapshot::default();
    let reason = snapshot.keep_reason(root.path(), &candidate, &[7]).unwrap();
    assert!(reason.starts_with(GATE_RUNNING_PATH), "{reason}");
    drop(held);

    let held = hold_gate_owner_lock_for_tests(root.path(), "unit", "p77-unit", None);
    let mut snapshot = GateWitnessSnapshot::default();
    let reason = snapshot.keep_reason(root.path(), &candidate, &[7]).unwrap();
    assert!(reason.starts_with(GATE_RUNNING_UNKNOWN_OWNER), "{reason}");
    drop(held);
}
