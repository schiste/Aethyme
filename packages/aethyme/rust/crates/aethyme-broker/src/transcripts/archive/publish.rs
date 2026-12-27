//! Publishing an archive and removing the original.

use super::*;

pub(super) fn row_for(
    transcript: &Transcript,
    bytes_in: u64,
    bytes_out: u64,
    sha256: &str,
    now_ms: i64,
) -> ArchiveRow {
    ArchiveRow {
        original_path: transcript.path.clone(),
        archive_path: transcript.destination.clone(),
        provider: transcript.provider.label().into(),
        agent_session_id: transcript.agent_session_id.clone(),
        bytes_in,
        bytes_out,
        sha256: sha256.into(),
        archived_at: now_ms,
    }
}

impl Entries {
    /// Remove the copy (the source still exists) and its index row.
    pub(super) fn discard_copy(&self, index: &Index, transcript: &Transcript) {
        super::super::best_effort(self.destination_dir.unlink(&self.destination_name));
        super::super::best_effort(self.destination_dir.sync());
        super::super::best_effort(index.remove_archive(&transcript.path));
    }
}

/// Remove the source of a [`Published`] copy, or discard the copy.
///
/// The caller judges a whole batch against one host-wide observation it
/// renewed after the batch's last copy was verified
/// ([`OpenFiles::renew`]). Safety: the source is unlinked only when that
/// observation is complete and does not show it open, and, checked after
/// it, its size, mtime, inode and device are still the ones compressed
/// (once here and once more by `unlink_if`). Anything else discards the
/// copy and keeps the source. Residual window: a process that opens the
/// source after the batch observation and has not written by the unlink
/// would write to the unlinked file; that window is one listing per batch.
pub(crate) fn remove_published<P: OpenFileProbe>(
    index: &Index,
    open_files: &mut OpenFiles<P>,
    transcript: &Transcript,
    confinement: &Confinement<'_>,
    before: Stamp,
) -> Result<(), Skipped> {
    let entries = entries_for(transcript, confinement, false)?;
    let open = open_files.state_of(&transcript.path);
    if open != OpenState::Closed {
        entries.discard_copy(index, transcript);
        let reason = if open == OpenState::Open {
            SkipReason::OpenByProcess
        } else {
            SkipReason::OpenCheckUnavailable
        };
        return Err(Skipped::new(
            reason,
            "source open, or its open state unknown, before removal; copy discarded",
        ));
    }
    let unchanged = entries
        .source_dir
        .stamp(&entries.source_name)
        .is_ok_and(|now| now == before);
    if !unchanged {
        entries.discard_copy(index, transcript);
        return Err(Skipped::new(
            SkipReason::ModifiedDuringCompression,
            "source changed before removal; copy discarded",
        ));
    }
    entries
        .source_dir
        .unlink_if(&entries.source_name, before)
        .map_err(|error| Skipped::io("cannot remove", &transcript.path, &error))?;
    // The copy is durable already; a failure here only delays the removal's
    // durability, it cannot lose data.
    super::super::best_effort(entries.source_dir.sync());
    Ok(())
}

/// Open the source and destination entries beneath their roots.
fn entries_for(
    transcript: &Transcript,
    confinement: &Confinement<'_>,
    create_destination: bool,
) -> Result<Entries, Skipped> {
    let (source_dir, source_name) = confinement
        .source
        .parent_of(&transcript.path, false)
        .map_err(|error| unsafe_path(&transcript.path, &error))?;
    let (destination_dir, destination_name) = confinement
        .destination
        .parent_of(&transcript.destination, create_destination)
        .map_err(|error| unsafe_path(&transcript.destination, &error))?;
    Ok(Entries {
        source_dir,
        source_name,
        destination_dir,
        destination_name,
    })
}
