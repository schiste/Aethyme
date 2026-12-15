//! Honest cleanup for the lane's children, directories and ledger rows: what
//! is expected is ignored by name, and anything else is reported.

use std::io::ErrorKind;
use std::path::Path;
use std::process::Child;

use super::ledger::{self, LedgerRow};

/// Kill every child, then wait for each, so none outlives the caller.
///
/// A child that already exited makes `kill` fail with `InvalidInput`, which
/// is the expected race and is ignored; any other failure is reported.
pub(super) fn reap(children: &mut [&mut Child], what: &str) {
    for child in children.iter_mut() {
        match child.kill() {
            Err(error) if error.kind() != ErrorKind::InvalidInput => {
                crate::warn_unrecorded::<(), _>(&format!("kill the {what}"), Err(error));
            }
            _ => {}
        }
    }
    for child in children.iter_mut() {
        crate::warn_unrecorded(&format!("wait for the {what}"), child.wait());
    }
}

/// Remove `path` recursively. A missing path is already clean; a failure
/// leaves residue on disk and is reported.
pub(super) fn remove_tree(path: &Path, what: &str) {
    match std::fs::remove_dir_all(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            crate::warn_unrecorded::<(), _>(
                &format!("remove the {what} {}", path.display()),
                Err(error),
            );
        }
        _ => {}
    }
}

/// Append `rows` to the ledger. A failure loses budget and kill-criteria
/// accounting, so it is reported on stderr and pushed onto `errors` for the
/// run report.
pub(super) fn record(main_root: &Path, rows: &[LedgerRow], errors: &mut Vec<String>) {
    if let Err(error) = ledger::append(main_root, rows) {
        let message = format!("cannot append {} proof ledger row(s): {error}", rows.len());
        crate::warn_unrecorded::<(), _>("record proof results", Err(&message));
        errors.push(message);
    }
}
