//! The walk that removes a pinned tree.

use super::*;

impl PinnedTreeRemoval {
    #[cfg(test)]
    pub(super) fn remove_with_hooks<F, G>(
        self,
        keep_until_last: Option<&str>,
        deadline: Option<Instant>,
        before_directory_open: &mut F,
        after_witness_unlink: &mut G,
    ) -> io::Result<TreeRemoval>
    where
        F: FnMut() -> io::Result<()>,
        G: FnMut() -> io::Result<()>,
    {
        self.remove_with_hooks_and_progress(
            keep_until_last,
            deadline,
            before_directory_open,
            after_witness_unlink,
            &mut || Ok(()),
            |_| Ok(()),
        )
        .map(|(outcome, _entries_reclaimed, _bytes)| outcome)
        .map_err(|error| error.source)
    }

    pub(super) fn remove_with_hooks_and_progress<F, G, M, V>(
        self,
        keep_until_last: Option<&str>,
        deadline: Option<Instant>,
        before_directory_open: &mut F,
        after_witness_unlink: &mut G,
        before_mutation: &mut M,
        validate_witness: V,
    ) -> Result<(TreeRemoval, usize, u64), super::super::TreeRemovalError>
    where
        F: FnMut() -> io::Result<()>,
        G: FnMut() -> io::Result<()>,
        M: FnMut() -> io::Result<()>,
        V: FnOnce(&[u8]) -> io::Result<()>,
    {
        let mut entries_reclaimed = 0;
        let mut observed_regular_bytes = 0u64;
        // Unattended removal takes the host deleter slot at its first
        // batch; whatever this removal took goes back when it returns,
        // so the caller's judging that follows never holds it.
        let _host_slot = super::super::super::unattended_pacing::TreeRemovalSlotScope::enter();
        let result = (|| -> io::Result<TreeRemoval> {
            let keep = keep_until_last.map(CString::new).transpose().map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidInput, "witness name contains NUL")
            })?;
            if keep.as_ref().is_some_and(|name| {
                name.as_bytes().contains(&b'/')
                    || name.as_bytes() == b"."
                    || name.as_bytes() == b".."
            }) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "witness name must be a single ordinary path component",
                ));
            }
            let witness_backup = if let Some(witness) = keep.as_ref() {
                Some(read_witness(self.root.as_raw_fd(), witness)?)
            } else {
                None
            };
            if let Some(backup) = witness_backup.as_ref() {
                validate_witness(&backup.bytes)?;
            }
            let mut witness_identity = witness_backup.as_ref().map(|backup| backup.identity);
            let mut witness_removed = false;
            let mut attempts_left = TREE_REMOVAL_ATTEMPTS;
            loop {
                attempts_left -= 1;
                self.ensure_root_binding()?;
                match drain_directory(
                    &self,
                    keep.as_ref(),
                    deadline,
                    before_directory_open,
                    before_mutation,
                    &mut entries_reclaimed,
                    &mut observed_regular_bytes,
                ) {
                    // The witness and the root are unlinked below
                    // outside the batch gate: hold the host deleter slot
                    // for them too (an empty tree took none yet). The
                    // witness is in place here, so stopping is resumable.
                    Ok(TreeRemoval::Complete)
                        if !super::super::super::unattended_pacing::ensure_host_deleter_slot(
                            deadline,
                        ) =>
                    {
                        if witness_removed {
                            restore_witness(
                                self.root.as_raw_fd(),
                                keep.as_ref().expect("removed witness has a name"),
                                witness_backup
                                    .as_ref()
                                    .expect("removed witness has a backup"),
                                before_mutation,
                            )?;
                        }
                        return Ok(TreeRemoval::Interrupted);
                    }
                    Ok(TreeRemoval::Complete) => {}
                    Ok(TreeRemoval::Interrupted) => {
                        if witness_removed {
                            restore_witness(
                                self.root.as_raw_fd(),
                                keep.as_ref().expect("removed witness has a name"),
                                witness_backup
                                    .as_ref()
                                    .expect("removed witness has a backup"),
                                before_mutation,
                            )?;
                        }
                        return Ok(TreeRemoval::Interrupted);
                    }
                    Err(error) => {
                        return Err(restore_after_failure(
                            error,
                            witness_removed,
                            self.root.as_raw_fd(),
                            keep.as_ref(),
                            witness_backup.as_ref(),
                            before_mutation,
                        ));
                    }
                }

                if let (Some(witness), Some(identity), Some(backup)) =
                    (keep.as_ref(), witness_identity, witness_backup.as_ref())
                    && !witness_removed
                {
                    before_mutation()?;
                    self.ensure_root_binding()?;
                    ensure_named_regular_file(self.root.as_raw_fd(), witness, identity)?;
                    match unlink_at(self.root.as_raw_fd(), witness, false) {
                        Ok(()) => entries_reclaimed = entries_reclaimed.saturating_add(1),
                        Err(error) if error.kind() == io::ErrorKind::NotFound => {
                            witness_removed = true;
                            return Err(restore_after_failure(
                                changed_entry_error(),
                                witness_removed,
                                self.root.as_raw_fd(),
                                keep.as_ref(),
                                Some(backup),
                                before_mutation,
                            ));
                        }
                        Err(error) => return Err(error),
                    }
                    witness_removed = true;
                    if let Err(error) = after_witness_unlink() {
                        return Err(restore_after_failure(
                            error,
                            witness_removed,
                            self.root.as_raw_fd(),
                            keep.as_ref(),
                            Some(backup),
                            before_mutation,
                        ));
                    }
                }

                let final_unlink = before_mutation()
                    .and_then(|()| self.ensure_root_binding())
                    .and_then(|()| unlink_at(self.parent.as_raw_fd(), &self.name, true));
                match final_unlink {
                    Ok(()) => {
                        entries_reclaimed = entries_reclaimed.saturating_add(1);
                        // A witness may be restored and unlinked again on
                        // retries. Count it only once after final success.
                        if let Some(backup) = witness_backup.as_ref() {
                            observed_regular_bytes =
                                observed_regular_bytes.saturating_add(backup.bytes.len() as u64);
                        }
                        return Ok(TreeRemoval::Complete);
                    }
                    Err(error)
                        if error.kind() == io::ErrorKind::DirectoryNotEmpty
                            && attempts_left > 0 =>
                    {
                        if witness_removed {
                            witness_identity = Some(restore_witness(
                                self.root.as_raw_fd(),
                                keep.as_ref().expect("removed witness has a name"),
                                witness_backup
                                    .as_ref()
                                    .expect("removed witness has a backup"),
                                before_mutation,
                            )?);
                            witness_removed = false;
                        }
                    }
                    Err(error) => {
                        return Err(restore_after_failure(
                            error,
                            witness_removed,
                            self.root.as_raw_fd(),
                            keep.as_ref(),
                            witness_backup.as_ref(),
                            before_mutation,
                        ));
                    }
                }
            }
        })();
        result
            .map(|outcome| (outcome, entries_reclaimed, observed_regular_bytes))
            .map_err(|source| super::super::TreeRemovalError {
                source,
                entries_reclaimed,
            })
    }
}
