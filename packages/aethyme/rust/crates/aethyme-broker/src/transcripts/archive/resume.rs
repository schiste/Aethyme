//! Finishing an archive an earlier run began.

use super::*;

/// Finish an archive an interrupted run published but did not complete:
/// the destination must decode to exactly the source's bytes.
pub(super) fn resume<P: OpenFileProbe>(
    context: &mut ArchiveContext<'_, P>,
    transcript: &Transcript,
    entries: &Entries,
    before: Stamp,
) -> Result<Published, Skipped> {
    let started = Instant::now();
    let (source_file, opened) = entries
        .source_dir
        .open_read(&entries.source_name)
        .map_err(|error| Skipped::io("cannot read", &transcript.path, &error))?;
    if opened != before {
        return Err(Skipped::new(
            SkipReason::ModifiedDuringCompression,
            "source changed before it could be compared",
        ));
    }
    let source = digest_reader(source_file, context.pacer)
        .map_err(|error| Skipped::io("cannot read", &transcript.path, &error))?;
    let destination = transcript.destination.display().to_string();
    let conflict = |detail: String| Skipped::new(SkipReason::DestinationConflict, detail);
    let (copy_file, copy_stamp) = entries
        .destination_dir
        .open_read(&entries.destination_name)
        .map_err(|error| conflict(format!("{destination} exists and cannot be read: {error}")))?;
    let copy = digest_compressed(copy_file, context.pacer)
        .map_err(|error| conflict(format!("{destination} exists and does not decode: {error}")))?;
    if copy != source {
        let ours = context
            .index
            .archive_for(&transcript.path)
            .ok()
            .flatten()
            .is_some_and(|row| row.sha256 == copy.1);
        if ours {
            // This lane's copy of an older version of a source that has
            // since changed: the source is the newer data, so the stale copy
            // goes and the source is archived afresh once it is idle again.
            entries.discard_copy(context.index, transcript);
            return Err(Skipped::new(
                SkipReason::ModifiedDuringCompression,
                "source changed after an earlier run published its copy; stale copy discarded",
            ));
        }
        return Err(conflict(format!(
            "{destination} exists with different content"
        )));
    }
    // The copy may predate a durable sync: make it durable before relying
    // on it.
    if let Err(error) = entries.destination_dir.sync() {
        return Err(Skipped::new(
            SkipReason::SyncFailed,
            format!(
                "cannot sync {}: {error}; source kept",
                transcript.destination.display()
            ),
        ));
    }
    let verify_time = started.elapsed();
    let indexed = context
        .index
        .archive_for(&transcript.path)
        .ok()
        .flatten()
        .is_some_and(|row| row.sha256 == source.1);
    if !indexed {
        let row = row_for(
            transcript,
            source.0,
            copy_stamp.len,
            &source.1,
            context.now_ms,
        );
        context
            .index
            .record_archive(&row)
            .map_err(|error| Skipped::new(SkipReason::Io, error))?;
    }
    Ok(Published {
        archived: Archived {
            bytes_in: source.0,
            bytes_out: copy_stamp.len,
            sha256: source.1,
            resumed: true,
            compress_time: Duration::ZERO,
            verify_time,
        },
        before,
    })
}

pub(super) fn unsafe_path(path: &Path, error: &io::Error) -> Skipped {
    Skipped::new(
        SkipReason::UnsafePath,
        format!("{}: {error}", path.display()),
    )
}
