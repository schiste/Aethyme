//! The tombstone a checkout retired before snapshots left at its path.
//!
//! Retirement no longer writes tombstones (the snapshot ref holds the work
//! and `start --reuse` restores it), but sessions retired earlier still have
//! one, and every reader below keeps working. When the lane removed a closed
//! session's checkout (its work in Git, or saved in a verified recovery
//! archive), the path did not simply vanish: a directory stayed there
//! holding only
//! [`TOMBSTONE_FILE`], a short plain-text note saying when the session was
//! retired, that its work is saved (and where), and the one command that
//! brings the checkout back at the same path (`broker start --reuse
//! <path>`, which restores it from its archive or recreates it from its
//! branch). An agent coming back hours later finds an explanation and a way
//! back instead of a missing directory.
//!
//! Every lane that walks checkout folders recognises a tombstone
//! ([`is_checkout_tombstone`]): the strip pass keeps it as `tombstone`, the
//! closed and cleaned laps skip it (and remove it once it has expired), and
//! reuse removes it under the lifecycle claim before restoring. `start`
//! never hands a recorded path out again, so a tombstone's path is never
//! allocated to a new session. Git's registration of the checkout was
//! removed when it was retired, so `git worktree add` at the same path works
//! once the tombstone is gone.

use super::*;

mod tombstone_checks;
mod tombstone_notes;
mod tombstone_removal;

pub(crate) use tombstone_checks::is_checkout_tombstone;
pub(crate) use tombstone_checks::is_tombstone_leftover;
pub(crate) use tombstone_checks::may_be_retired_checkout;
pub(crate) use tombstone_checks::read_checkout_tombstone;
pub(crate) use tombstone_notes::note_archive;
pub(crate) use tombstone_notes::restore_command;
pub(crate) use tombstone_notes::write_tombstone_note;
pub(crate) use tombstone_removal::remove_checkout_tombstone;
pub(crate) use tombstone_removal::remove_checkout_tombstone_holding;
pub(crate) use tombstone_removal::remove_tombstone_leftover;

/// The one file a tombstone holds.
pub(crate) const TOMBSTONE_FILE: &str = "ARCHIVED-SESSION.txt";

/// The first line of [`TOMBSTONE_FILE`].
pub(crate) const TOMBSTONE_HEADER: &str = "aethyme: retired session checkout";

/// The longest a tombstone file may be.
const TOMBSTONE_MAX_BYTES: u64 = 16 * 1024;

#[cfg(test)]
mod tests {
    use super::*;

    /// A tombstone whose directory cannot be removed keeps its note.
    /// Mutation caught: not writing the note back.
    #[cfg(unix)]
    #[test]
    fn a_tombstone_whose_directory_stays_keeps_its_note() {
        use std::os::unix::fs::PermissionsExt;
        // Permissions do not stop root.
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("checkout");
        let note = format!("{TOMBSTONE_HEADER}\narchive: /x/y\n");
        write_tombstone_note(&path, &note).unwrap();
        let mode = |mode| {
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(mode)).unwrap();
        };
        mode(0o500);
        let removed = remove_checkout_tombstone(&path);
        mode(0o700);
        assert!(!removed);
        assert_eq!(read_checkout_tombstone(&path).unwrap(), Some(note));
    }

    /// What cannot be read is an error, not a folder without a tombstone.
    /// Mutation caught: reading an unreadable directory as none.
    #[cfg(unix)]
    #[test]
    fn a_tombstone_that_cannot_be_read_is_an_error() {
        use std::os::unix::fs::PermissionsExt;
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("checkout");
        assert!(may_be_retired_checkout(&path));
        write_tombstone_note(&path, TOMBSTONE_HEADER).unwrap();
        let mode = |mode| {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        mode(0o000);
        let read = read_checkout_tombstone(&path);
        let asked = may_be_retired_checkout(&path);
        mode(0o700);
        assert!(read.is_err());
        assert!(asked);
        std::fs::remove_file(path.join(TOMBSTONE_FILE)).unwrap();
        assert!(may_be_retired_checkout(&path));
        std::fs::write(path.join("work.txt"), "content\n").unwrap();
        assert!(!may_be_retired_checkout(&path));
    }

    #[test]
    fn only_a_lone_tombstone_file_is_a_tombstone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("checkout");
        assert!(!is_checkout_tombstone(&path));
        std::fs::create_dir(&path).unwrap();
        std::fs::write(
            path.join(TOMBSTONE_FILE),
            format!("{TOMBSTONE_HEADER}\narchive: /x/y\n"),
        )
        .unwrap();
        assert!(is_checkout_tombstone(&path));
        let note = read_checkout_tombstone(&path).unwrap().unwrap();
        assert_eq!(note_archive(&note), Some(PathBuf::from("/x/y")));
        std::fs::write(path.join("work.txt"), "content\n").unwrap();
        assert!(
            !is_checkout_tombstone(&path),
            "a folder with content is not one"
        );
        assert!(!remove_checkout_tombstone(&path));
        assert!(path.join("work.txt").exists());
        std::fs::remove_file(path.join("work.txt")).unwrap();
        assert!(remove_checkout_tombstone(&path));
        assert!(!path.exists());
        assert_eq!(
            restore_command(Path::new("/pool/it's")),
            "aethyme broker start --reuse '/pool/it'\\''s'"
        );
    }
}
