//! The staging pass over the rows.

use super::*;

/// [`stage_retained_rows_resuming`], asking `out_of_time` before every
/// `check_every`th row (tests run out of budget at a chosen row).
pub(super) fn stage_retained_rows_checking(
    path: &Path,
    cutoff: i64,
    resume: Option<&StagingResume>,
    check_every: u64,
    out_of_time: &mut dyn FnMut() -> bool,
) -> io::Result<Staging> {
    let recorded = resume.and_then(|resume| resume.temporary_path(path));
    let discard_recorded = || {
        if let Some(recorded) = &recorded {
            remove_recorded_temporary(recorded);
        }
    };
    let done = |result: UnattendedTrim, resumed_from_bytes: u64| -> io::Result<Staging> {
        Ok(Staging {
            result: Err(result),
            resumed_from_bytes,
        })
    };
    let finished = |outcome: MetricsTrim| -> io::Result<Staging> {
        discard_recorded();
        done(
            UnattendedTrim::Finished {
                outcome,
                rows: RowCounts::default(),
            },
            0,
        )
    };
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return finished(MetricsTrim::Refused(
                "the command metrics log is a symlink and is never rewritten by GC".into(),
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return finished(MetricsTrim::Missing);
        }
        Err(error) => return Err(error),
    }
    let mut source = match open_regular_file_nonblocking(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return finished(MetricsTrim::Missing);
        }
        Err(error) if error.kind() == io::ErrorKind::InvalidInput => {
            return finished(MetricsTrim::Refused(format!(
                "the command metrics log is not a regular file: {error}"
            )));
        }
        Err(error) => return Err(error),
    };
    let opened = source.metadata()?;
    let directory = path.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "the command metrics log has no parent",
        )
    })?;
    let resumed = match resume {
        Some(resume) => resume_staged_temporary(path, &mut source, &opened, cutoff, resume)?,
        None => None,
    };
    let (mut temporary, mut progress) = match resumed {
        Some(resumed) => resumed,
        None => {
            discard_recorded();
            // `with_synced_temporary`'s naming, so a temporary left by a
            // stopped trim of either kind is recognised and removed by the
            // next one.
            let temporary = tempfile::Builder::new()
                .prefix(TEMPORARY_PREFIX)
                .rand_bytes(TEMPORARY_RANDOM_LEN)
                .tempfile_in(directory)?;
            crate::host_state::protect_host_state_path(temporary.path(), false)?;
            (temporary, StagingProgress::default())
        }
    };
    let resumed_from_bytes = progress.staged_len;
    let mut exhausted = false;
    {
        source.seek(SeekFrom::Start(progress.staged_len))?;
        let unread = opened.len().saturating_sub(progress.staged_len);
        let mut reader =
            BufReader::with_capacity(STAGE_BUFFER_BYTES, Read::take(&mut source, unread));
        let file = temporary.as_file_mut();
        file.seek(SeekFrom::Start(progress.staged_after))?;
        let mut writer = BufWriter::with_capacity(STAGE_BUFFER_BYTES, file);
        let mut line = Vec::new();
        let mut rows_until_deadline_check = 0_u64;
        loop {
            if rows_until_deadline_check == 0 {
                if out_of_time() {
                    exhausted = true;
                    break;
                }
                rows_until_deadline_check = check_every.max(1);
            }
            rows_until_deadline_check -= 1;
            line.clear();
            let read = reader.read_until(b'\n', &mut line)?;
            if read == 0 || line.last() != Some(&b'\n') {
                break;
            }
            progress.staged_len = progress.staged_len.saturating_add(read as u64);
            if progress.rows.keep(&line, cutoff, &mut progress.newest) {
                writer.write_all(&line)?;
                progress.staged_after = progress.staged_after.saturating_add(read as u64);
            }
        }
        writer.flush()?;
    }
    if exhausted {
        if progress.staged_len == 0 {
            // Nothing staged: dropping the temporary removes it.
            return done(
                UnattendedTrim::BudgetExhausted {
                    bytes_scanned: 0,
                    resume: None,
                },
                resumed_from_bytes,
            );
        }
        // Synced before it is recorded, so a record never describes bytes
        // a crash could lose.
        temporary.as_file().sync_all()?;
        let fingerprint = source_fingerprint(&mut source, progress.staged_len)?;
        let (device, inode) = file_identity(&opened).ok_or_else(|| {
            io::Error::new(io::ErrorKind::Unsupported, "the log has no inode number")
        })?;
        let name = temporary
            .path()
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        temporary.keep().map_err(|error| error.error)?;
        return done(
            UnattendedTrim::BudgetExhausted {
                bytes_scanned: progress.staged_len,
                resume: Some(Box::new(StagingResume {
                    device,
                    inode,
                    fingerprint,
                    source_offset: progress.staged_len,
                    staged_bytes: progress.staged_after,
                    removed: progress.rows.removed,
                    kept: progress.rows.kept,
                    newest: progress.newest,
                    cutoff,
                    temporary: name,
                    recorded_at_ms: crate::clock::epoch_ms(),
                })),
            },
            resumed_from_bytes,
        );
    }
    let rows = progress.rows;
    if rows.removed == 0 {
        // Dropping the temporary removes it; the log is left as it is.
        return done(
            UnattendedTrim::Finished {
                outcome: MetricsTrim::NothingExpired {
                    attempts: 1,
                    stale_temporaries_removed: 0,
                },
                rows,
            },
            resumed_from_bytes,
        );
    }
    if let Some(newest_row_ts) = progress.newest.filter(|newest| *newest < cutoff) {
        return done(
            UnattendedTrim::ClockSuspect {
                cutoff,
                newest_row_ts,
                rows,
            },
            resumed_from_bytes,
        );
    }
    temporary.as_file().sync_all()?;
    Ok(Staging {
        result: Ok(StagedLog {
            temporary,
            _source: source,
            source: opened,
            staged_len: progress.staged_len,
            staged_after: progress.staged_after,
            rows,
        }),
        resumed_from_bytes,
    })
}
