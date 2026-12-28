//! Tombstones that name an archive.

use super::*;

/// A branch-saved tombstone still restores, and a repository with no pool
/// proves there is no archive. Mutation caught: an unbound pool, or an
/// archive directory not made yet, read as unknown.
#[test]
fn a_branch_tombstone_and_a_repository_without_a_pool_are_not_refused() {
    let (_owner, _storage, mut broker) = fixture();
    assert_eq!(
        broker.lookup_recovery_archive(1, None),
        ArchiveLookup::NoneProven
    );
    let (session, worktree) = closed(&mut broker, "branch saved", |_| {});
    assert_eq!(run(&mut broker).retired_clean, 1);
    write_branch_tombstone(&worktree, session.id);
    assert!(broker.recreate_retired_checkout(&worktree).unwrap());
    assert!(worktree.join("base.txt").is_file());
}

/// Past the artifact max age a tombstone goes when the restore does not
/// need it: it names no archive, or the one this repository's record
/// names. One naming an archive the record does not stays. Mutations
/// caught: removing a tombstone whose archive only it names, ignoring the
/// age.
#[test]
fn a_tombstone_past_the_max_age_goes_unless_only_it_names_the_archive() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree, _) = retired_with_archive(&mut broker, "max age");
    assert!(broker.tombstone_older_than_without_need(session.id, &worktree, 0));
    assert!(!broker.tombstone_older_than_without_need(session.id, &worktree, 3_600_000));
    // A record that names another archive: the note is the only link.
    let note = note_at(&worktree);
    let named = crate::broker::tombstone::note_archive(&note).unwrap();
    let elsewhere = named.with_file_name("not-the-recorded-one");
    let rewritten = note.replace(
        &named.display().to_string(),
        &elsewhere.display().to_string(),
    );
    assert_ne!(rewritten, note);
    std::fs::write(
        worktree.join(crate::broker::tombstone::TOMBSTONE_FILE),
        rewritten,
    )
    .unwrap();
    assert!(!broker.tombstone_older_than_without_need(session.id, &worktree, 0));
}

/// A tombstone expires only when its archive is proven gone. Mutation
/// caught: reading a directory that is gone with its volume as a removed
/// archive.
#[test]
fn a_tombstone_stays_while_its_archive_cannot_be_looked_at() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree, _) = retired_with_archive(&mut broker, "not expired");
    let archive = broker.newest_recovery_archive(session.id).unwrap();
    assert!(!broker.tombstone_expired(&worktree));
    let root = archive.parent().unwrap().to_path_buf();
    let away = root.with_file_name("away");
    std::fs::rename(&root, &away).unwrap();
    assert!(!broker.tombstone_expired(&worktree));
    std::fs::rename(&away, &root).unwrap();
    std::fs::remove_dir_all(&archive).unwrap();
    assert!(broker.tombstone_expired(&worktree));
}

/// The tombstone names the archive the retirement wrote, not one a
/// listing finds. An unreadable record is preserved, counted and started
/// afresh. Mutations caught: looking the archive up again, dropping the
/// unreadable text, never replacing the record.
#[test]
fn the_tombstone_names_the_archive_the_retirement_wrote() {
    let (_owner, _storage, mut broker) = fixture();
    broker
        .store_ref()
        .meta_set(ARCHIVED_SESSIONS_KEY, "not json")
        .unwrap();
    let (session, worktree) = closed(&mut broker, "exact archive", |worktree| {
        std::fs::write(worktree.join("notes.txt"), "untracked notes\n").unwrap();
    });
    let decoy = broker
        .recovery_archive_root()
        .unwrap()
        .join(format!("{}-decoy", session.id));
    std::fs::create_dir_all(&decoy).unwrap();
    let manifest = decoy.join(crate::cleanup_resolve::MANIFEST_FILE);
    std::fs::write(&manifest, "{}").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&manifest)
        .unwrap()
        .set_modified(std::time::SystemTime::now() + Duration::from_secs(86_400))
        .unwrap();
    assert_eq!(archive_run(&mut broker).retired_archived, 1);
    let named = crate::broker::tombstone::note_archive(&note_at(&worktree)).unwrap();
    assert_ne!(named, decoy);
    assert!(
        named.join(crate::cleanup_resolve::MANIFEST_FILE).is_file(),
        "{}",
        named.display()
    );
    let record = broker
        .store_ref()
        .meta_get(ARCHIVED_SESSIONS_KEY)
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::from_str::<std::collections::BTreeMap<i64, PathBuf>>(&record).unwrap(),
        std::collections::BTreeMap::from([(session.id, named)])
    );
    // The tombstone alone is enough to restore from.
    assert!(broker.recreate_retired_checkout(&worktree).unwrap());
    assert!(worktree.join("notes.txt").is_file());
}

/// While the record cannot be read, and after it started afresh, a
/// session that may have been in it stays unknown, one that cannot have
/// been does not, and one it names is found. Mutations caught: reading
/// unreadable as none, not asking the preserved text, asking it for a
/// session closed later, reading an odd value as none.
#[test]
fn a_session_the_unreadable_record_may_name_stays_unknown() {
    let (_owner, _storage, mut broker) = fixture();
    let (before, _) = closed(&mut broker, "before", |_| {});
    let set = |broker: &crate::Broker, key: &str, text: &str| {
        broker.store_ref().meta_set(key, text).unwrap();
    };
    let unknown = |broker: &crate::Broker, session_id: i64| {
        matches!(
            broker.lookup_recovery_archive(session_id, None),
            ArchiveLookup::Unknown(_)
        )
    };
    set(&broker, ARCHIVED_SESSIONS_KEY, "{\"1\":\"/arch");
    assert!(unknown(&broker, before.id));
    // An object of session ids tells who it does not name.
    let odd = format!("{{\"{}\":null}}", before.id + 1_000);
    set(&broker, ARCHIVED_SESSIONS_KEY, &odd);
    assert_eq!(
        broker.lookup_recovery_archive(before.id, None),
        ArchiveLookup::NoneProven
    );
    assert!(unknown(&broker, before.id + 1_000));
    // Another format may name anyone.
    set(&broker, ARCHIVED_SESSIONS_KEY, "{\"sessions\":{}}");
    assert!(unknown(&broker, before.id));
    // Started afresh by an earlier binary: the preserved text still may
    // name it.
    set(&broker, ARCHIVED_SESSIONS_KEY, "{}");
    set(
        &broker,
        archive_lookup::UNREADABLE_RECORDS_KEY,
        &serde_json::json!([{
            "at_ms": crate::clock::epoch_ms(),
            "text": "{\"1\":\"/arch",
        }])
        .to_string(),
    );
    assert!(unknown(&broker, before.id));
    // One closed later cannot be in it.
    std::thread::sleep(Duration::from_millis(20));
    let (after, _) = closed(&mut broker, "after", |_| {});
    assert_eq!(
        broker.lookup_recovery_archive(after.id, None),
        ArchiveLookup::NoneProven
    );
    // A preserved text that names an archive out of reach is asked.
    set(
        &broker,
        archive_lookup::UNREADABLE_RECORDS_KEY,
        &serde_json::json!([{
            "at_ms": crate::clock::epoch_ms(),
            "text": format!("{{\"{}\":\"/no/such/place/{}-a\",\"1000000\":null}}", before.id, before.id),
        }])
        .to_string(),
    );
    assert_eq!(
        broker.recorded_archive(before.id).unwrap(),
        Some(PathBuf::from(format!("/no/such/place/{}-a", before.id)))
    );
    assert!(unknown(&broker, before.id));
}

/// What a killed command left of a tombstone (an empty directory, or an
/// empty note in it) comes back like any retired checkout; content is
/// never touched. Mutations caught: adopting the empty directory,
/// removing it before the lookup, taking content for a leftover.
#[test]
fn an_empty_directory_where_the_tombstone_was_is_restored() {
    let (_owner, _storage, mut broker) = fixture();
    let (_session, worktree, _) = retired_with_archive(&mut broker, "killed");
    let file = worktree.join(crate::broker::tombstone::TOMBSTONE_FILE);
    std::fs::remove_file(&file).unwrap();
    let archives = broker
        .pool_recovery_archive_root(false)
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let away = archives.with_file_name(".archives-away");
    std::fs::rename(&archives, &away).unwrap();
    assert!(broker.recreate_retired_checkout(&worktree).is_err());
    assert!(worktree.is_dir());
    std::fs::rename(&away, &archives).unwrap();
    std::fs::write(worktree.join("work.txt"), "content\n").unwrap();
    assert!(!broker.recreate_retired_checkout(&worktree).unwrap());
    assert!(worktree.join("work.txt").is_file());
    std::fs::remove_file(worktree.join("work.txt")).unwrap();
    std::fs::write(&file, "").unwrap();
    assert!(broker.recreate_retired_checkout(&worktree).unwrap());
    assert!(worktree.join("notes.txt").is_file());
}
