//! When a gate cache built by Cargo 1.100 or later was last used.

use super::*;

/// A recompile moves only the unit's own directory, three levels below the
/// profile, and must still count as a use.
#[test]
fn a_recompiled_unit_counts_as_a_use_of_its_cache() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("rust-workspace-v3");
    let unit = cache.join("debug/build/work/aaaaaaaaaaaaaaaa");
    std::fs::create_dir_all(unit.join("fingerprint")).unwrap();
    std::fs::write(cache.join("debug/.cargo-lock"), "").unwrap();
    let old = UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    let recent = old + std::time::Duration::from_secs(3_600);
    for (path, when) in [
        (unit.join("fingerprint"), recent),
        (cache.join("debug/.cargo-lock"), old),
        (cache.join("debug/build"), old),
        (cache.join("debug"), old),
        (cache.clone(), old),
    ] {
        std::fs::File::open(path)
            .unwrap()
            .set_modified(when)
            .unwrap();
    }

    assert_eq!(last_used_at_ms(&cache), Some(1_700_003_600_000));
    assert_eq!(
        crate::cargo_target_prune::last_unit_write(&cache.join("debug"), &mut || true),
        Err(()),
        "the scan stops at its deadline"
    );
}
