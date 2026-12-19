use super::*;
use Scenario::*;

#[test]
fn isolated_upgrade_matrix() {
    let scratch = tempfile::tempdir().unwrap();
    for (scenario, outcome) in [
        (Fresh, "upgraded"),
        (PreviousPair, "upgraded"),
        (Offline, "upgraded"),
        (MixedPair, "binary_skew"),
        (OldSession, "drain_sessions"),
        (InsufficientSpace, "insufficient_space"),
        (BeforeSwitch, "restored"),
        (AfterSwitch, "restored"),
        (CorruptBackup, "backup_invalid"),
        (Rollback, "restored"),
        (RebuildFailure, "rebuild_unavailable"),
        (OptOut, "opted_out"),
        (DryRun, "dry_run"),
    ] {
        let report = simulate(scratch.path(), scenario).unwrap();
        assert_eq!(report.outcome, outcome, "{scenario:?}");
        assert_eq!(report.authoritative_records, 1);
        assert!(report.identities_preserved);
        assert_eq!(
            report.backup_verified,
            matches!(outcome, "upgraded" | "restored")
        );
        assert_eq!(
            report.surfaces_verified,
            if outcome == "upgraded" { 4 } else { 0 }
        );
        assert_eq!(report.recovery_us.is_some(), outcome == "restored");
        println!("{}", serde_json::to_string(&report).unwrap());
    }
}

#[test]
fn rollback_preserves_unknown_generation_and_refuses_damaged_backup() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    files::fixture(root, PreviousPair).unwrap();
    let old = files::read(root, "current").unwrap();
    let new = b"reviewed generation";
    let approved = transaction::plan(&old, new, &files::inventory(root).unwrap()).unwrap();
    files::publish(root, "journal", &serde_json::to_vec(&approved).unwrap()).unwrap();
    files::publish(root, "backup", &old).unwrap();
    files::publish(
        root,
        "sources",
        &transaction::backup_sources(&files::inventory(root).unwrap()).unwrap(),
    )
    .unwrap();
    files::publish(root, "current", b"unknown").unwrap();
    assert!(transaction::recover(root, &approved).is_err());
    assert_eq!(files::read(root, "current").unwrap(), b"unknown");
    files::publish(root, "current", new).unwrap();
    fs::write(root.join("backup"), b"damaged").unwrap();
    assert!(transaction::recover(root, &approved).is_err());
    assert_eq!(files::read(root, "current").unwrap(), new);
}
