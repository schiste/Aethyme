//! Looking up the recovery archive of a session.

use super::*;

impl Broker {
    /// The archive a restore of `session_id`'s checkout must use: the one its
    /// tombstone names (`named`), else the one recorded with the session,
    /// else the newest in either archive directory. An archive that is named
    /// but can be neither read nor proven gone is `Unknown`, unless it turns
    /// up under the same name in an archive directory. Operation archives,
    /// which restore does not read, are never returned.
    pub(crate) fn lookup_recovery_archive(
        &self,
        session_id: i64,
        named: Option<&Path>,
    ) -> ArchiveLookup {
        let _span = crate::phase_telemetry::span("checkout_restore_archive_lookup");
        match self.lookup_recovery_archive_inner(session_id, named) {
            Ok(Some(archive)) => ArchiveLookup::Found(archive),
            Ok(None) => ArchiveLookup::NoneProven,
            Err(reason) => ArchiveLookup::Unknown(reason),
        }
    }

    fn lookup_recovery_archive_inner(
        &self,
        session_id: i64,
        named: Option<&Path>,
    ) -> Result<Option<PathBuf>, UnknownArchive> {
        let mut unproven = Vec::new();
        if let Some(named) = named {
            if !named_for_session(named, session_id) || is_operation_archive(named) {
                return Err(UnknownArchive::new(
                    format!(
                        "its tombstone names {}, which is not a recovery archive of session {session_id}",
                        named.display()
                    ),
                    format!(
                        "Correct the `archive:` line in its {}, or move the tombstone's directory aside",
                        super::super::super::tombstone::TOMBSTONE_FILE
                    ),
                ));
            }
            match archive_present(named) {
                Some(true) => return Ok(Some(named.to_path_buf())),
                Some(false) => {}
                None => unproven.push(named.to_path_buf()),
            }
        }
        let recorded = self
            .recorded_archive(session_id)
            .map_err(|error| self.unknown_record(error))?
            .filter(|recorded| {
                !is_operation_archive(recorded) && Some(recorded.as_path()) != named
            });
        if let Some(recorded) = recorded {
            match archive_present(&recorded) {
                // Never another archive in place of the one the tombstone
                // names, except a copy of it under the same name.
                Some(true)
                    if unproven
                        .iter()
                        .all(|missing| missing.file_name() == recorded.file_name()) =>
                {
                    return Ok(Some(recorded));
                }
                Some(_) => {}
                None => unproven.push(recorded),
            }
        }
        let roots = self.checked_recovery_archive_roots().ok_or_else(|| {
            UnknownArchive::unresolved_roots(
                self.store_ref()
                    .repository_worktree_binding()
                    .ok()
                    .map(|binding| binding.state),
            )
        })?;
        // A named archive in an archive directory that was never made (or was
        // removed whole) below a directory that is still there is gone.
        unproven.retain(|archive| {
            !roots
                .iter()
                .any(|root| archive.parent() == Some(root.path.as_path()) && root.plainly_absent())
        });
        let found = session_archives(&roots, session_id, false)?;
        if let Some(missing) = unproven.first() {
            return found
                .into_iter()
                .find(|archive| {
                    unproven
                        .iter()
                        .all(|missing| missing.file_name() == archive.file_name())
                })
                .map(Some)
                .ok_or_else(|| UnknownArchive::archive(missing));
        }
        Ok(found.into_iter().next_back())
    }

    fn unknown_record(&self, error: RecordUnreadable) -> UnknownArchive {
        match error {
            RecordUnreadable::Database => UnknownArchive::new(
                "the broker database cannot be read",
                "Wait until no other command holds it",
            ),
            RecordUnreadable::Text(key) => {
                let database = shell_quote(&self.store_ref().db_path().to_string_lossy());
                UnknownArchive::new(
                    "the record of archived sessions cannot be read",
                    format!(
                        "It starts afresh at the next retirement through an archive, but a session closed before that stays refused. Read what it holds with `sqlite3 -readonly {database} \"SELECT value FROM meta WHERE key = '{key}'\"`; if this session has an archive, restore it by hand as its README.md describes. Once the record can be read"
                    ),
                )
            }
        }
    }

    /// The archive recorded with `session_id`, if any. Where the record was
    /// unreadable once and started afresh, its preserved texts are asked too,
    /// for a session closed before that: it can have been recorded in them.
    pub(in super::super) fn recorded_archive(
        &self,
        session_id: i64,
    ) -> Result<Option<PathBuf>, RecordUnreadable> {
        let read = |key| {
            self.store_ref()
                .meta_get(key)
                .map_err(|_| RecordUnreadable::Database)
        };
        if let Some(text) = read(ARCHIVED_SESSIONS_KEY)?
            && let Some(archive) = entry_in(&text, session_id)
                .map_err(|()| RecordUnreadable::Text(ARCHIVED_SESSIONS_KEY))?
        {
            return Ok(Some(archive));
        }
        let Some(preserved) = read(UNREADABLE_RECORDS_KEY)? else {
            return Ok(None);
        };
        let unreadable = || RecordUnreadable::Text(UNREADABLE_RECORDS_KEY);
        let preserved: Vec<UnreadableRecord> =
            serde_json::from_str(&preserved).map_err(|_| unreadable())?;
        // Closed, not cleaned: a lost cleaned record is written again later.
        let closed_at = self
            .store_ref()
            .session(session_id)
            .ok()
            .and_then(|session| session.closed_at);
        for record in preserved.iter().rev() {
            if closed_at.is_some_and(|closed_at| closed_at > record.at_ms) {
                continue;
            }
            if let Some(archive) = entry_in(&record.text, session_id).map_err(|()| unreadable())? {
                return Ok(Some(archive));
            }
        }
        Ok(None)
    }
}
