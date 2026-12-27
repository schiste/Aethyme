//! Abandoning a pending journal and forgetting an abandoned one.

use super::*;

impl Broker {
    /// Retire an ineligible frozen journal after the operator confirms its
    /// exact digest. This archives only the journal bytes: it never resumes,
    /// replans, or removes any retained row, file, worktree, or artifact.
    pub(crate) fn gc_abandon_pending(
        &mut self,
        confirm: &str,
    ) -> Result<GcJournalAbandonReport, BrokerOpError> {
        if !is_sha256_digest(confirm) {
            return Err(BrokerOpError::GcConfirmationNotSha256);
        }

        let main_root = self.main_root().to_path_buf();
        let _lock = GcLock::acquire_waiting(&main_root, GC_LOCK_FOREGROUND_WAIT)?;
        let state_directory = main_root.join(".aethyme");
        let directory_identity = gc_state_directory_identity(&state_directory)?;
        let journal_path = state_directory.join("gc-journal.json");
        let Some(pending) =
            read_gc_state_file(&journal_path, &state_directory, directory_identity)?
        else {
            return Err(gc_archive_refusal(
                "no pending journal exists; review a fresh `aethyme broker gc plan`",
            ));
        };
        let journal: GcJournal = serde_json::from_slice(&pending.bytes).map_err(|error| {
            BrokerOpError::InvalidGcJournal {
                reason: error.to_string(),
            }
        })?;
        if !gc_journal_schema_is_revocable(journal.schema_version) {
            return Err(BrokerOpError::InvalidGcJournal {
                reason: format!(
                    "schema {} is unknown and cannot be safely abandoned (supported schemas: 2, {} and {})",
                    journal.schema_version, GC_LEGACY_PLAN_SCHEMA_VERSION, GC_PLAN_SCHEMA_VERSION,
                ),
            });
        }
        if !is_sha256_digest(&journal.digest) {
            return Err(BrokerOpError::InvalidGcJournal {
                reason: "pending journal digest is not a full SHA-256 value".into(),
            });
        }
        if !journal.digest.eq_ignore_ascii_case(confirm) {
            return Err(BrokerOpError::GcAbandonConfirmationMismatch {
                expected: journal.digest,
                actual: confirm.to_owned(),
            });
        }

        let archive_name = format!(
            "{GC_JOURNAL_ARCHIVE_PREFIX}{}{GC_JOURNAL_ARCHIVE_SUFFIX}",
            journal.digest.to_ascii_lowercase()
        );
        let (archive_directory, archive_directory_identity) =
            ensure_gc_journal_archive_directory(&state_directory, directory_identity)?;
        let archive_path = archive_directory.join(&archive_name);
        let bytes_archived = pending.bytes.len() as u64;
        archive_gc_journal_bytes(
            &archive_directory,
            archive_directory_identity,
            &archive_path,
            &pending.bytes,
        )?;

        if gc_state_directory_identity(&state_directory)? != directory_identity {
            return Err(gc_archive_refusal(
                "state directory identity changed before clearing the active journal",
            ));
        }
        let Some(current) =
            read_gc_state_file(&journal_path, &state_directory, directory_identity)?
        else {
            return Err(gc_archive_refusal(
                "active journal disappeared after it was archived",
            ));
        };
        if current.identity != pending.identity || current.bytes != pending.bytes {
            return Err(gc_archive_refusal(
                "active journal changed after the archive was written; it was left in place",
            ));
        }
        drop(current);
        drop(pending);
        std::fs::remove_file(&journal_path).map_err(|source| gc_io(&journal_path, source))?;
        sync_gc_state_directory(&state_directory, directory_identity)?;

        Ok(GcJournalAbandonReport {
            digest: journal.digest,
            archive_path: format!(".aethyme/{GC_JOURNAL_ARCHIVE_DIRECTORY}/{archive_name}"),
            bytes_archived,
        })
    }

    /// Remove only a previously abandoned journal or its known atomic-write
    /// temporary files after the operator confirms its plan digest. This
    /// never touches GC candidates or changes an active journal.
    pub(crate) fn gc_forget_abandoned(
        &mut self,
        confirm: &str,
    ) -> Result<GcJournalForgetReport, BrokerOpError> {
        if !is_sha256_digest(confirm) {
            return Err(BrokerOpError::GcConfirmationNotSha256);
        }

        let main_root = self.main_root().to_path_buf();
        let _lock = GcLock::acquire_waiting(&main_root, GC_LOCK_FOREGROUND_WAIT)?;
        let state_directory = main_root.join(".aethyme");
        let state_identity = gc_state_directory_identity(&state_directory)?;
        let Some((archive_directory, archive_directory_identity)) =
            existing_gc_journal_archive_directory(&state_directory, state_identity)?
        else {
            return Err(gc_archive_refusal(
                "no matching abandoned journal exists; nothing was forgotten",
            ));
        };
        let archive_name = format!(
            "{GC_JOURNAL_ARCHIVE_PREFIX}{}{GC_JOURNAL_ARCHIVE_SUFFIX}",
            confirm.to_ascii_lowercase()
        );
        let archive_path = archive_directory.join(&archive_name);
        let archive = read_gc_state_file_with_link_limit(
            &archive_path,
            &archive_directory,
            archive_directory_identity,
            2,
        )?;
        let archive_journal = if let Some(archive) = &archive {
            let journal: GcJournal = serde_json::from_slice(&archive.bytes).map_err(|error| {
                gc_archive_refusal(format!("archived journal is not valid JSON: {error}"))
            })?;
            if !gc_journal_schema_is_revocable(journal.schema_version)
                || !journal.digest.eq_ignore_ascii_case(confirm)
            {
                return Err(gc_archive_refusal(
                    "archived journal schema or digest does not match the confirmation",
                ));
            }
            Some(journal)
        } else {
            None
        };

        let active_path = state_directory.join("gc-journal.json");
        if let Some(active) = read_gc_state_file(&active_path, &state_directory, state_identity)? {
            let active_journal: GcJournal =
                serde_json::from_slice(&active.bytes).map_err(|error| {
                    gc_archive_refusal(format!(
                        "active journal cannot be checked before forgetting an archive: {error}"
                    ))
                })?;
            if !gc_journal_schema_is_revocable(active_journal.schema_version) {
                return Err(gc_archive_refusal(
                    "active journal has an unknown schema; no archive was forgotten",
                ));
            }
            if archive
                .as_ref()
                .is_some_and(|archive| active.bytes == archive.bytes)
            {
                return Err(gc_archive_refusal(
                    "the active journal still needs this exact archive for crash recovery; retry `gc abandon` first",
                ));
            }
        }

        let mut bytes_forgotten = 0_u64;
        let temporary_bytes = if let Some(archive) = archive {
            let links = gc_state_file_link_count(
                &archive
                    .file
                    .metadata()
                    .map_err(|source| gc_io(&archive_path, source))?,
            );
            if links == 2 {
                remove_interrupted_gc_archive_link(
                    &archive_directory,
                    archive_directory_identity,
                    &archive_path,
                    archive.identity,
                    &archive.bytes,
                )?;
            } else if links != 1 {
                return Err(gc_archive_refusal(
                    "archive has an unexpected number of hard links",
                ));
            }
            // Validate and retire all remaining matching temporary entries
            // before unlinking the durable archive. A suspicious temp entry
            // must not make us lose the archive as evidence on refusal.
            let temporary_bytes = remove_gc_journal_archive_temporaries(
                &archive_directory,
                archive_directory_identity,
                &archive_name,
                confirm,
            )?;
            let Some(current) = read_gc_state_file(
                &archive_path,
                &archive_directory,
                archive_directory_identity,
            )?
            else {
                return Err(gc_archive_refusal(
                    "archive disappeared before it could be forgotten",
                ));
            };
            if current.identity != archive.identity || current.bytes != archive.bytes {
                return Err(gc_archive_refusal(
                    "archive changed before it could be forgotten",
                ));
            }
            bytes_forgotten = bytes_forgotten.saturating_add(current.bytes.len() as u64);
            drop(current);
            drop(archive);
            std::fs::remove_file(&archive_path).map_err(|source| gc_io(&archive_path, source))?;
            sync_gc_state_directory(&archive_directory, archive_directory_identity)?;
            temporary_bytes
        } else {
            remove_gc_journal_archive_temporaries(
                &archive_directory,
                archive_directory_identity,
                &archive_name,
                confirm,
            )?
        };
        if archive_journal.is_none() && temporary_bytes == 0 {
            return Err(gc_archive_refusal(
                "no matching abandoned journal or atomic-write temporary exists; nothing was forgotten",
            ));
        }
        bytes_forgotten = bytes_forgotten.saturating_add(temporary_bytes);
        Ok(GcJournalForgetReport {
            digest: archive_journal.map_or_else(|| confirm.to_ascii_lowercase(), |j| j.digest),
            bytes_forgotten,
        })
    }
}
