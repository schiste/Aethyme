//! Archiving one transcript.

use super::*;

/// Archive one transcript up to a published, indexed copy (steps 1-5 of the
/// module documentation); the source is removed later, in a batch, by
/// [`remove_published`].
pub(crate) fn archive_one<P: OpenFileProbe>(
    context: &mut ArchiveContext<'_, P>,
    transcript: &Transcript,
    confinement: &Confinement<'_>,
) -> Result<Published, Skipped> {
    if transcript.path.to_str().is_none() || transcript.destination.to_str().is_none() {
        return Err(Skipped::new(
            SkipReason::UnsupportedPath,
            "path is not UTF-8",
        ));
    }
    let (source_dir, source_name) = confinement
        .source
        .parent_of(&transcript.path, false)
        .map_err(|error| unsafe_path(&transcript.path, &error))?;
    let before = source_dir
        .stamp(&source_name)
        .map_err(|error| unsafe_path(&transcript.path, &error))?;
    match context.open_files.state_of(&transcript.path) {
        OpenState::Closed => {}
        OpenState::Open => {
            return Err(Skipped::new(SkipReason::OpenByProcess, "open by a process"));
        }
        OpenState::Unknown => {
            return Err(Skipped::new(
                SkipReason::OpenCheckUnavailable,
                "open-file listing incomplete",
            ));
        }
    }
    let (destination_dir, destination_name) = confinement
        .destination
        .parent_of(&transcript.destination, true)
        .map_err(|error| unsafe_path(&transcript.destination, &error))?;
    destination_dir
        .make_private()
        .map_err(|error| Skipped::io("cannot restrict", &transcript.destination, &error))?;
    let entries = Entries {
        source_dir,
        source_name,
        destination_dir,
        destination_name,
    };
    match entries.destination_dir.exists(&entries.destination_name) {
        Ok(true) => return resume(context, transcript, &entries, before),
        Ok(false) => {}
        Err(error) => return Err(Skipped::io("cannot stat", &transcript.destination, &error)),
    }

    let compress_started = Instant::now();
    let (source_file, opened) = entries
        .source_dir
        .open_read(&entries.source_name)
        .map_err(|error| unsafe_path(&transcript.path, &error))?;
    if opened != before {
        return Err(Skipped::new(
            SkipReason::ModifiedDuringCompression,
            "source changed before compression started",
        ));
    }
    let temporary = entries
        .destination_dir
        .create_temp(TEMP_PREFIX, TEMP_SUFFIX)
        .map_err(|error| {
            Skipped::io(
                "cannot create a temporary file beside",
                &transcript.destination,
                &error,
            )
        })?;
    let (bytes_in, sha256) = compress_into(source_file, &temporary.file, context.pacer)
        .map_err(|error| Skipped::io("cannot compress", &transcript.path, &error))?;
    let compress_time = compress_started.elapsed();
    context.hooks.after_compress(&transcript.path);

    let after = entries.source_dir.stamp(&entries.source_name).ok();
    if after != Some(before) || bytes_in != before.len {
        return Err(Skipped::new(
            SkipReason::ModifiedDuringCompression,
            "size, mtime or inode changed while compressing; copy discarded",
        ));
    }

    let verify_started = Instant::now();
    if let (Some(directory), Ok(name)) = (transcript.destination.parent(), temporary.name.to_str())
    {
        context.hooks.before_verify(&directory.join(name));
    }
    let verified = entries
        .destination_dir
        .open_read(&temporary.name)
        .and_then(|(file, _)| digest_compressed(file, context.pacer));
    let verify_time = verify_started.elapsed();
    match verified {
        Ok((length, digest)) if length == bytes_in && digest == sha256 => {}
        Ok(_) => {
            return Err(Skipped::new(
                SkipReason::VerifyFailed,
                "compressed copy decodes to different bytes; source kept",
            ));
        }
        Err(error) => {
            return Err(Skipped::new(
                SkipReason::VerifyFailed,
                format!("compressed copy does not decode: {error}; source kept"),
            ));
        }
    }
    let bytes_out = temporary
        .file
        .metadata()
        .map(|metadata| metadata.len())
        .unwrap_or(0);

    match temporary.publish(&entries.destination_name) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            return Err(Skipped::new(
                SkipReason::DestinationConflict,
                "destination appeared meanwhile",
            ));
        }
        Err(error) => {
            // The link may exist but is not proven durable: drop it, keep the
            // source, record no row.
            if entries
                .destination_dir
                .exists(&entries.destination_name)
                .unwrap_or(false)
            {
                entries.discard_copy(context.index, transcript);
            }
            return Err(Skipped::new(
                SkipReason::SyncFailed,
                format!(
                    "cannot publish {} durably: {error}; source kept",
                    transcript.destination.display()
                ),
            ));
        }
    }
    let row = row_for(transcript, bytes_in, bytes_out, &sha256, context.now_ms);
    if let Err(error) = context.index.record_archive(&row) {
        // Without its index row a copy cannot be restored with its hash
        // checked; keep the source and drop the copy.
        entries.discard_copy(context.index, transcript);
        return Err(Skipped::new(SkipReason::Io, error));
    }
    if !context.hooks.after_publish(&transcript.path) {
        return Err(Skipped::new(
            SkipReason::Interrupted,
            "stopped after publishing",
        ));
    }
    Ok(Published {
        archived: Archived {
            bytes_in,
            bytes_out,
            sha256,
            resumed: false,
            compress_time,
            verify_time,
        },
        before,
    })
}
