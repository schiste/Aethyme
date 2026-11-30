use super::*;

fn file_aged(dir: &Path, name: &str, age: Duration) -> std::path::PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, b"x").unwrap();
    let file = std::fs::File::options().write(true).open(&path).unwrap();
    file.set_modified(SystemTime::now() - age).unwrap();
    path
}

const DAY: Duration = Duration::from_secs(24 * 3600);

#[test]
fn an_old_temp_file_is_removed() {
    let dir = tempfile::tempdir().unwrap();
    let old = file_aged(dir.path(), "tmp_idx_AbC123", DAY * 2);
    let rev = file_aged(dir.path(), "tmp_rev_AbC123", DAY * 3);

    let rule = remove_stale(dir.path(), SystemTime::now(), MIN_AGE, 100);

    assert_eq!(rule.removed, 2, "{rule:?}");
    assert!(!old.exists() && !rev.exists());
}

#[test]
fn a_young_temp_file_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let young = file_aged(dir.path(), "tmp_pack_live", Duration::from_secs(3600));
    let edge = file_aged(dir.path(), "tmp_idx_edge", DAY - Duration::from_secs(600));

    let rule = remove_stale(dir.path(), SystemTime::now(), MIN_AGE, 100);

    assert_eq!(rule.removed, 0, "{rule:?}");
    assert_eq!(rule.kept_by_reason.get("too_young"), Some(&2), "{rule:?}");
    assert!(young.exists() && edge.exists());
}

#[test]
fn a_future_modification_time_counts_as_young() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tmp_idx_future");
    std::fs::write(&path, b"x").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(SystemTime::now() + DAY * 3)
        .unwrap();

    let rule = remove_stale(dir.path(), SystemTime::now(), MIN_AGE, 100);

    assert_eq!(rule.removed, 0, "{rule:?}");
    assert!(path.exists());
}

#[test]
fn only_files_named_tmp_are_candidates() {
    let dir = tempfile::tempdir().unwrap();
    let pack = file_aged(dir.path(), "pack-0123abcd.pack", DAY * 30);
    let idx = file_aged(dir.path(), "pack-0123abcd.idx", DAY * 30);
    let other = file_aged(dir.path(), "tmpfile", DAY * 30);

    let rule = remove_stale(dir.path(), SystemTime::now(), MIN_AGE, 100);

    assert_eq!(rule.examined, 0, "{rule:?}");
    assert!(pack.exists() && idx.exists() && other.exists());
}

#[test]
fn a_directory_or_link_named_tmp_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let sub = dir.path().join("tmp_dir");
    std::fs::create_dir(&sub).unwrap();
    std::fs::File::open(&sub)
        .unwrap()
        .set_modified(SystemTime::now() - DAY * 5)
        .unwrap();
    let target = file_aged(dir.path(), "precious", DAY * 5);
    let link = dir.path().join("tmp_link");
    std::os::unix::fs::symlink(&target, &link).unwrap();

    let rule = remove_stale(dir.path(), SystemTime::now(), MIN_AGE, 100);

    assert_eq!(rule.removed, 0, "{rule:?}");
    assert_eq!(
        rule.kept_by_reason.get("not_a_regular_file"),
        Some(&2),
        "{rule:?}"
    );
    assert!(sub.exists() && target.exists() && link.symlink_metadata().is_ok());
}

#[test]
fn a_pass_removes_at_most_its_cap() {
    let dir = tempfile::tempdir().unwrap();
    for index in 0..5 {
        file_aged(dir.path(), &format!("tmp_idx_{index}"), DAY * 2);
    }

    let rule = remove_stale(dir.path(), SystemTime::now(), MIN_AGE, 3);

    assert_eq!(rule.removed, 3, "{rule:?}");
    assert_eq!(rule.kept_by_reason.get("pass_cap"), Some(&2), "{rule:?}");
}

#[test]
fn a_missing_pack_directory_is_not_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let rule = remove_stale(&dir.path().join("absent"), SystemTime::now(), MIN_AGE, 3);
    assert_eq!(rule.skipped, None);
    assert_eq!(rule.removed, 0);
}
