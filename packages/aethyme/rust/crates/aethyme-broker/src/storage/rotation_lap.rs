//! One lap of the rotation journal.

use super::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) struct PreparationRotationJournalLap {
    pub(super) resource_db_path: PathBuf,
    pub(super) cache_root: PathBuf,
    /// The identity the journal holds the rows under: the live one, or the
    /// saved one while debts pending across a device renumber finish.
    pub(super) root_identity: Vec<u8>,
    /// The live identity, when the lap walks rows under a saved one.
    pub(super) live_identity: Option<Vec<u8>>,
    pub(super) generation: u64,
    pub(super) finished: bool,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl PreparationRotationJournalLap {
    fn keep_incomplete(&self) {
        let marked = crate::preparation::rotation_journal::mark_lap_incomplete(
            &self.resource_db_path,
            &self.cache_root,
            &self.root_identity,
        );
        // Recovery moves the root row on to the live identity once the last
        // debt saved under the old one completes; the lap then lives there.
        if marked.is_err()
            && let Some(live) = self.live_identity.as_deref()
            && crate::preparation::rotation_journal::mark_lap_incomplete(
                &self.resource_db_path,
                &self.cache_root,
                live,
            )
            .is_ok()
        {
            return;
        }
        crate::warn_unrecorded("retain incomplete preparation rotation journal lap", marked);
    }

    pub(super) fn finish(&mut self, sweep_complete: bool) -> bool {
        if self.finished {
            return sweep_complete;
        }
        if !sweep_complete {
            self.keep_incomplete();
            self.finished = true;
            return false;
        }
        let current_identity =
            crate::preparation::rotation_debt::DirectoryIdentity::capture(&self.cache_root)
                .and_then(|identity| identity.encode());
        if !matches!(current_identity, Ok(identity) if identity == self.root_identity.as_slice()) {
            self.keep_incomplete();
            self.finished = true;
            return false;
        }
        match crate::preparation::rotation_journal::acknowledge_lap(
            &self.resource_db_path,
            &self.cache_root,
            &self.root_identity,
            self.generation,
        ) {
            Ok(()) => {
                self.finished = true;
                true
            }
            Err(error) => {
                crate::warn_unrecorded(
                    "acknowledge completed preparation rotation journal lap",
                    Err::<(), _>(error),
                );
                self.keep_incomplete();
                self.finished = true;
                false
            }
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Drop for PreparationRotationJournalLap {
    fn drop(&mut self) {
        if !self.finished {
            self.keep_incomplete();
            self.finished = true;
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn preparation_rotation_journal_root_identity(
    cache_root: &Path,
    expected_root_identity: Option<&[u8]>,
    deadline: std::time::Instant,
) -> Result<Option<Vec<u8>>, ()> {
    if check_preparation_sweep_deadline(deadline).is_err() {
        return Err(());
    }
    let identity = match crate::preparation::rotation_debt::DirectoryIdentity::capture(cache_root) {
        Ok(identity) => identity.encode().map(Some).map_err(|_| ())?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match crate::preparation::rotation_debt::cache_root_absent_under_observed_parent(
                cache_root, deadline,
            ) {
                Ok(true) => None,
                _ => return Err(()),
            }
        }
        Err(_) => return Err(()),
    };
    if expected_root_identity.is_some_and(|expected| identity.as_deref() != Some(expected)) {
        return Err(());
    }
    Ok(identity)
}
