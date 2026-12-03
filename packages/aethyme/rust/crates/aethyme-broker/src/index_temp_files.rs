//! Removal of abandoned private index files.
//!
//! The broker hashes and snapshots a checkout through private Git indexes
//! under `<common>/aethyme-broker/indexes` (`index-*.tmp`, `snapshot-*.tmp`,
//! their `.lock` siblings, pathspec files). Each is removed when its command
//! ends; a killed command leaves it.
//!
//! The directory and its `aethyme-broker` parent must be real directories
//! (never links), and only names the broker creates are candidates:
//! `index-*.tmp` and `snapshot-*.tmp` with their `.lock` siblings, and the
//! `.tmp*` pathspec files. A file is removed only when it is a regular file
//! directly in that directory and was last modified more than 24 hours ago, which no live
//! command approaches. Anything else (a directory, a link, a young file, a
//! file whose age cannot be read) is kept and counted.

use std::path::Path;
use std::time::{Duration, SystemTime};

use crate::ref_backlog::RuleSummary;

/// A file must be at least this old.
pub(crate) const MIN_AGE: Duration = Duration::from_secs(24 * 3600);
/// Files one pass removes at most.
pub(crate) const FILES_PER_PASS: usize = 2_000;

/// A name the broker's private-index code creates.
fn is_broker_temp_name(name: &str) -> bool {
    let stem = name.strip_suffix(".lock").unwrap_or(name);
    ((name.starts_with("index-") || name.starts_with("snapshot-")) && stem.ends_with(".tmp"))
        || name.starts_with(".tmp")
}

/// Remove the stale files of `index_dir`, at most `cap`.
pub(crate) fn remove_stale(
    index_dir: &Path,
    now: SystemTime,
    min_age: Duration,
    cap: usize,
) -> RuleSummary {
    let _span = crate::phase_telemetry::span("ref_backlog_index_tmp");
    let mut rule = RuleSummary {
        ran: true,
        ..RuleSummary::default()
    };
    // Neither the directory nor its parent may be a link: a link would
    // point the removal somewhere the broker did not create.
    let real_directory =
        |path: &Path| std::fs::symlink_metadata(path).map(|meta| meta.file_type().is_dir());
    for path in index_dir.parent().into_iter().chain([index_dir]) {
        match real_directory(path) {
            Ok(true) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return rule,
            _ => {
                rule.skip("index_directory_not_real");
                return rule;
            }
        }
    }
    let entries = match std::fs::read_dir(index_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return rule,
        Err(_) => {
            rule.skip("index_directory_unreadable");
            return rule;
        }
    };
    for entry in entries {
        let Ok(entry) = entry else {
            rule.keep("entry_unreadable");
            continue;
        };
        rule.examined += 1;
        let path = entry.path();
        if !entry.file_name().to_str().is_some_and(is_broker_temp_name) {
            rule.keep("unrecognised_name");
            continue;
        }
        // `symlink_metadata`: a link is never followed or removed.
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            rule.keep("metadata_unreadable");
            continue;
        };
        if !metadata.file_type().is_file() {
            rule.keep("not_a_regular_file");
            continue;
        }
        let Ok(modified) = metadata.modified() else {
            rule.keep("age_unknown");
            continue;
        };
        // A modification time in the future counts as young.
        if now.duration_since(modified).is_ok_and(|age| age >= min_age) {
            if rule.removed as usize >= cap {
                rule.keep("pass_cap");
                continue;
            }
            match std::fs::remove_file(&path) {
                Ok(()) => rule.removed += 1,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => rule.keep("remove_failed"),
            }
        } else {
            rule.keep("too_young");
        }
    }
    rule
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file_aged(dir: &Path, name: &str, age: Duration) -> std::path::PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, b"x").unwrap();
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(SystemTime::now() - age).unwrap();
        path
    }

    #[test]
    fn index_sweeper_removes_old_files_and_keeps_young_ones() {
        let dir = tempfile::tempdir().unwrap();
        let day = Duration::from_secs(24 * 3600);
        let old = file_aged(dir.path(), "snapshot-1-1.tmp", day * 2);
        let old_lock = file_aged(dir.path(), "snapshot-1-1.tmp.lock", day * 2);
        let young = file_aged(dir.path(), "snapshot-2-1.tmp", Duration::from_secs(3600));
        let edge = file_aged(dir.path(), "index-2-2.tmp", day - Duration::from_secs(600));
        std::fs::create_dir(dir.path().join("snapshot-9-9.tmp")).unwrap();
        let foreign = file_aged(dir.path(), "notes.txt", day * 2);

        let rule = remove_stale(dir.path(), SystemTime::now(), MIN_AGE, 100);

        assert_eq!(rule.removed, 2, "{rule:?}");
        assert!(!old.exists() && !old_lock.exists());
        assert!(young.exists() && edge.exists() && foreign.exists());
        assert_eq!(rule.kept_by_reason.get("unrecognised_name"), Some(&1));
        assert_eq!(rule.kept_by_reason.get("too_young"), Some(&2), "{rule:?}");
        assert_eq!(rule.kept_by_reason.get("not_a_regular_file"), Some(&1));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_indexes_directory_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let day = Duration::from_secs(24 * 3600);
        let elsewhere = dir.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        let victim = file_aged(&elsewhere, "snapshot-1-1.tmp", day * 2);
        let parent = dir.path().join("aethyme-broker");
        std::fs::create_dir(&parent).unwrap();
        std::os::unix::fs::symlink(&elsewhere, parent.join("indexes")).unwrap();
        let rule = remove_stale(&parent.join("indexes"), SystemTime::now(), MIN_AGE, 10);
        assert_eq!(rule.skipped.as_deref(), Some("index_directory_not_real"));
        assert!(victim.exists());

        // A linked parent is refused the same way.
        let linked_parent = dir.path().join("linked");
        std::os::unix::fs::symlink(dir.path(), &linked_parent).unwrap();
        let rule = remove_stale(
            &linked_parent.join("elsewhere"),
            SystemTime::now(),
            MIN_AGE,
            10,
        );
        assert_eq!(rule.skipped.as_deref(), Some("index_directory_not_real"));
        assert!(victim.exists());
    }

    #[test]
    fn a_missing_directory_is_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let rule = remove_stale(&dir.path().join("absent"), SystemTime::now(), MIN_AGE, 10);
        assert!(rule.ran && rule.skipped.is_none() && rule.removed == 0);
    }
}
