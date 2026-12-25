//! Replacing the log with the staged rows.

use super::*;

/// Under the exclusive append lock: filter what was appended since staging,
/// append it to the staged temporary, and publish that over the log with the
/// reviewed trim's checks (a version change before the rename restarts the
/// attempt; the replaced inode's late tail is copied forward after it).
pub(in super::super) fn publish_staged_rows(
    main_root: &Path,
    path: &Path,
    cutoff: i64,
    mut staged: StagedLog,
    max_attempts: u32,
    settle: Duration,
    at: &mut dyn FnMut(TrimPoint),
) -> io::Result<UnattendedTrim> {
    // What staging found, reported with an outcome that removed nothing.
    let staged_rows = staged.rows;
    let unchanged = |outcome: MetricsTrim| UnattendedTrim::Finished {
        outcome,
        rows: staged_rows,
    };
    let mut stale_temporaries_removed = 0;
    for attempt in 1..=max_attempts {
        let exclusive = match lock_exclusive(main_root) {
            Ok(Some(exclusive)) => exclusive,
            Ok(None) => continue,
            Err(error) => {
                return Ok(unchanged(MetricsTrim::LockUnavailable(format!(
                    "the command metrics append lock is unavailable ({error}); nothing was trimmed"
                ))));
            }
        };
        stale_temporaries_removed += remove_stale_temporaries(path, Some(staged.temporary.path()));
        let mut file = match open_regular_file_nonblocking(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(unchanged(MetricsTrim::Missing));
            }
            Err(error) if error.kind() == io::ErrorKind::InvalidInput => {
                return Ok(unchanged(MetricsTrim::Refused(format!(
                    "the command metrics log is not a regular file: {error}"
                ))));
            }
            Err(error) => return Err(error),
        };
        let opened = file.metadata()?;
        if !same_regular_file_version(&opened, &std::fs::symlink_metadata(path)?) {
            continue;
        }
        if !same_file(&staged.source, &opened) || opened.len() < staged.staged_len {
            // Another trim replaced the log (or something truncated it)
            // since staging: what was staged no longer describes its start.
            // Nothing was removed; the next run stages again.
            return Ok(unchanged(MetricsTrim::SkippedConcurrentAppend {
                attempts: attempt,
            }));
        }
        file.seek(SeekFrom::Start(staged.staged_len))?;
        let mut tail = Vec::new();
        Read::take(&mut file, opened.len() - staged.staged_len).read_to_end(&mut tail)?;
        if staged.staged_len.saturating_add(tail.len() as u64) != opened.len()
            || !same_regular_file_version(&opened, &file.metadata()?)
        {
            continue;
        }
        // The reviewed trim's rule for the tail too, an unterminated last
        // line included: it is kept as written.
        let mut tail_rows = RowCounts::default();
        let mut tail_after = Vec::with_capacity(tail.len());
        for line in tail.split_inclusive(|byte| *byte == b'\n') {
            if tail_rows.keep(line, cutoff, &mut None) {
                tail_after.extend_from_slice(line);
            }
        }
        {
            // An earlier attempt's tail is cut off before this one's.
            let temporary = staged.temporary.as_file_mut();
            temporary.set_len(staged.staged_after)?;
            temporary.seek(SeekFrom::Start(staged.staged_after))?;
            temporary.write_all(&tail_after)?;
            temporary.sync_all()?;
        }
        at(TrimPoint::BeforePublish { attempt });
        // A writer that does not take the lock may have written since the
        // tail was read. Publishing now would drop its row with the old inode.
        if !same_regular_file_version(&opened, &file.metadata()?)
            || !same_regular_file_version(&opened, &std::fs::symlink_metadata(path)?)
        {
            continue;
        }
        let StagedLog {
            temporary,
            staged_after,
            rows,
            ..
        } = staged;
        temporary.persist(path).map_err(|error| error.error)?;
        at(TrimPoint::AfterPublish { attempt });
        let recovered_tail_bytes = copy_late_tail(&mut file, opened.len(), path, settle)?;
        drop(exclusive);
        return Ok(UnattendedTrim::Finished {
            outcome: MetricsTrim::Trimmed {
                bytes_before: opened.len(),
                bytes_after: staged_after
                    .saturating_add(tail_after.len() as u64)
                    .saturating_add(recovered_tail_bytes),
                attempts: attempt,
                recovered_tail_bytes,
                stale_temporaries_removed,
            },
            rows: RowCounts {
                removed: rows.removed.saturating_add(tail_rows.removed),
                kept: rows.kept.saturating_add(tail_rows.kept),
            },
        });
    }
    Ok(unchanged(MetricsTrim::SkippedConcurrentAppend {
        attempts: max_attempts,
    }))
}
