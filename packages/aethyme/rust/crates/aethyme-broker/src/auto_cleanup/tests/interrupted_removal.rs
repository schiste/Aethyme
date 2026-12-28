//! Resuming a removal that stopped part-way.

use super::*;

/// Kept codes the removal lane reports for `worktree` over up to three
/// passes, and whether it is gone afterwards.
#[cfg(unix)]
fn kept_codes_over_passes(
    broker: &mut crate::Broker,
    worktree: &Path,
) -> (Vec<String>, Vec<AutoRemovedCheckout>) {
    let text = std::fs::canonicalize(worktree)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let mut codes = Vec::new();
    let mut removed = Vec::new();
    for _ in 0..3 {
        let report = broker.auto_cleanup_now(None).unwrap().unwrap();
        removed.extend(
            report
                .removed
                .iter()
                .filter(|r| r.worktree == text)
                .cloned(),
        );
        codes.extend(
            report
                .kept
                .iter()
                .filter(|kept| kept.worktree == text)
                .map(|kept| kept.code.clone()),
        );
        if !worktree.exists() || !codes.is_empty() {
            break;
        }
    }
    (codes, removed)
}

/// A pure tracked deletion is somebody's change unless the broker had
/// recorded starting to remove that checkout: without the record it is
/// kept under its own code, as an agent's uncommitted `rm -rf` must be;
/// with the record for this owner and HEAD the removal is finished. An
/// untracked file still keeps a recorded one.
#[cfg(unix)]
#[test]
fn an_interrupted_removal_of_a_closed_landed_checkout_is_resumed() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let (session, deleted) = closed_landed_checkout(&mut broker, "hand-deleted file");
    std::fs::remove_file(deleted.join("base.txt")).unwrap();

    let (codes, removed) = kept_codes_over_passes(&mut broker, &deleted);
    assert!(removed.is_empty(), "{removed:#?}");
    assert!(deleted.exists(), "no removal record: the deletion is kept");
    assert!(
        codes
            .iter()
            .any(|code| code == "unmarked_tracked_deletions"),
        "{codes:?}"
    );

    let canonical = std::fs::canonicalize(&deleted).unwrap();
    broker
        .record_removal_attempt(&canonical, session.id, &checkout_head_of(&deleted))
        .unwrap();
    let (codes, removed) = kept_codes_over_passes(&mut broker, &deleted);
    assert!(!deleted.exists(), "{codes:?}");
    assert_eq!(removed.len(), 1, "{removed:#?}");
    assert_eq!(removed[0].resumed_interrupted_removal, 1, "{removed:#?}");

    let (notes_session, with_notes) =
        closed_landed_checkout(&mut broker, "interrupted removal with notes");
    std::fs::remove_file(with_notes.join("base.txt")).unwrap();
    std::fs::write(with_notes.join("notes.txt"), "somebody's notes\n").unwrap();
    broker
        .record_removal_attempt(
            &std::fs::canonicalize(&with_notes).unwrap(),
            notes_session.id,
            &checkout_head_of(&with_notes),
        )
        .unwrap();
    let (codes, removed) = kept_codes_over_passes(&mut broker, &with_notes);
    assert!(removed.is_empty(), "{removed:#?}");
    assert!(with_notes.join("notes.txt").is_file());
    assert!(
        codes.iter().any(|code| code == "uncommitted_changes"),
        "{codes:?}"
    );
}

/// Strict cleanup removes only pristine checkouts, even one the broker
/// recorded starting to remove.
#[cfg(unix)]
#[test]
fn strict_cleanup_keeps_a_recorded_interrupted_removal() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(Some("[cleanup]\nstrict = true\n"));
    let (session, deleted) = closed_landed_checkout(&mut broker, "strict interrupted");
    std::fs::remove_file(deleted.join("base.txt")).unwrap();
    broker
        .record_removal_attempt(
            &std::fs::canonicalize(&deleted).unwrap(),
            session.id,
            &checkout_head_of(&deleted),
        )
        .unwrap();
    let (codes, removed) = kept_codes_over_passes(&mut broker, &deleted);
    assert!(removed.is_empty(), "{removed:#?}");
    assert!(deleted.exists());
    assert!(
        codes.iter().any(|code| code == "strict_tracked_deletions"),
        "{codes:?}"
    );
}

/// A record for another owner or another HEAD does not count.
#[cfg(unix)]
#[test]
fn a_removal_record_counts_only_for_its_owner_and_head() {
    let (_owner, _storage, broker) = landed_lane_fixture(None);
    let path = Path::new("/nonexistent/checkout");
    broker.record_removal_attempt(path, 7, "abc").unwrap();
    assert!(broker.removal_attempt_recorded(path, 7, "abc"));
    assert!(!broker.removal_attempt_recorded(path, 8, "abc"));
    assert!(!broker.removal_attempt_recorded(path, 7, "abd"));
    broker.clear_removal_attempt(path);
    assert!(!broker.removal_attempt_recorded(path, 7, "abc"));
}

#[test]
fn only_a_pure_tracked_deletion_reads_as_an_interrupted_removal() {
    use crate::auto_cleanup::interrupted_removal_deletions as deletions;
    // Worktree deletions of most tracked paths, Finder metadata aside.
    assert_eq!(
        deletions(" D a\0 D b/c\0?? b/.DS_Store\0", 4, false),
        Some(2)
    );
    // Strict mode counts Finder metadata as somebody's file.
    assert_eq!(deletions(" D a\0?? .DS_Store\0", 1, true), None);
    // A deletion of under a quarter of the tracked paths is a change.
    assert_eq!(deletions(" D a\0", 5, false), None);
    // Anything else keeps the checkout: a staged deletion or change, a
    // modification, a rename, an untracked file, a type change.
    for other in [
        "D  a\0",
        "M  a\0",
        " M a\0",
        "R  b\0a\0",
        "?? notes.txt\0",
        " T a\0",
        "MD a\0",
    ] {
        assert_eq!(
            deletions(&format!(" D z\0{other}"), 2, false),
            None,
            "{other:?}"
        );
    }
    assert_eq!(deletions("", 3, false), None, "a clean listing is not one");
}

/// A checkout tracking a submodule is never an interrupted removal: the
/// submodule's own history could go with it.
#[test]
fn a_tracked_submodule_is_never_an_interrupted_removal() {
    use crate::auto_cleanup::interrupted_removal_against_index as against;
    let blob = "100644 e69de29bb2d1d6434b8b29ae775ad8c2e48c5391 0\ta";
    let gitlink = "160000 e69de29bb2d1d6434b8b29ae775ad8c2e48c5391 0\tsub";
    assert_eq!(against(" D a\0", &format!("{blob}\0"), false), Some(1));
    assert_eq!(
        against(" D a\0", &format!("{blob}\0{gitlink}\0"), false),
        None
    );
}
