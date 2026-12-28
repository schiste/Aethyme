//! The last use of a target built by Cargo 1.100 or later.

use super::*;

/// Every time the older layout moved can stay old while the target is used
/// daily: only the recompiled unit's own directory tells.
#[test]
fn a_recompiled_unit_counts_as_a_use_of_its_target() {
    let tmp = tempfile::tempdir().unwrap();
    let target = tmp.path().join("target");
    let profile = target.join("debug");
    let unit = profile.join("build/work/aaaaaaaaaaaaaaaa");
    fs::create_dir_all(unit.join("fingerprint")).unwrap();
    fs::write(profile.join(".cargo-lock"), "").unwrap();
    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let recent = old + Duration::from_secs(3_600);
    for (path, when) in [
        (unit.join("fingerprint"), recent),
        (profile.join(".cargo-lock"), old),
        (profile.join("build"), old),
        (profile.clone(), old),
        (target.clone(), old),
    ] {
        let times = fs::FileTimes::new().set_modified(when).set_accessed(when);
        fs::File::open(path).unwrap().set_times(times).unwrap();
    }

    let (locks, last_use) = lock_then_read(&target);

    assert!(locks.is_some(), "no build holds it");
    assert_eq!(last_use, 1_700_003_600_000);
}
