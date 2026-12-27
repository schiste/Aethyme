//! Trimming rows older than the retention.

use super::*;

/// Drop rows with `ts < cutoff` from the log at `path`, keeping everything
/// else in its current order. `spare` is an unattended trim's resumable
/// temporary ([`resumable_temporary`]), which the stale-temporary sweep keeps.
pub(in super::super) fn trim_expired_rows(
    main_root: &Path,
    path: &Path,
    cutoff: i64,
    spare: Option<&Path>,
) -> io::Result<MetricsTrim> {
    trim_expired_rows_with(
        main_root,
        path,
        cutoff,
        TRIM_MAX_ATTEMPTS,
        TAIL_SETTLE,
        spare,
        &mut |_| {},
    )
}

pub(in super::super) fn trim_expired_rows_with(
    main_root: &Path,
    path: &Path,
    cutoff: i64,
    max_attempts: u32,
    settle: Duration,
    spare: Option<&Path>,
    at: &mut dyn FnMut(TrimPoint),
) -> io::Result<MetricsTrim> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Ok(MetricsTrim::Refused(
                "the command metrics log is a symlink and is never rewritten by GC".into(),
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(MetricsTrim::Missing),
        Err(error) => return Err(error),
    }
    let mut stale_temporaries_removed = 0;
    for attempt in 1..=max_attempts {
        let exclusive = match lock_exclusive(main_root) {
            Ok(Some(exclusive)) => exclusive,
            Ok(None) => continue,
            Err(error) => {
                return Ok(MetricsTrim::LockUnavailable(format!(
                    "the command metrics append lock is unavailable ({error}); nothing was trimmed"
                )));
            }
        };
        // Only a trim writes these: the reviewed one under this lock, an
        // unattended one also while staging without it. The sweep removes
        // only those older than any staging lasts, which were left by a trim
        // that stopped before its rename, except a resumable one.
        stale_temporaries_removed += remove_stale_temporaries(path, spare);
        let mut file = match open_regular_file_nonblocking(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(MetricsTrim::Missing);
            }
            Err(error) if error.kind() == io::ErrorKind::InvalidInput => {
                return Ok(MetricsTrim::Refused(format!(
                    "the command metrics log is not a regular file: {error}"
                )));
            }
            Err(error) => return Err(error),
        };
        let opened = file.metadata()?;
        if !same_regular_file_version(&opened, &std::fs::symlink_metadata(path)?) {
            continue;
        }
        let mut bytes = Vec::with_capacity(usize::try_from(opened.len()).unwrap_or(0));
        file.read_to_end(&mut bytes)?;
        if bytes.len() as u64 != opened.len()
            || !same_regular_file_version(&opened, &file.metadata()?)
        {
            continue;
        }
        let (after, removed, _malformed) = retained_metric_bytes_until(&bytes, cutoff, None)
            .expect("an unbounded metrics trim completes");
        if !removed {
            return Ok(MetricsTrim::NothingExpired {
                attempts: attempt,
                stale_temporaries_removed,
            });
        }
        let published = crate::atomic_file::with_synced_temporary(path, &after, |temporary| {
            at(TrimPoint::BeforePublish { attempt });
            // A writer that does not take the lock may have written since
            // the read. Publishing now would drop its row with the old inode.
            if !same_regular_file_version(&opened, &file.metadata()?)
                || !same_regular_file_version(&opened, &std::fs::symlink_metadata(path)?)
            {
                return Ok(false);
            }
            std::fs::rename(temporary, path)?;
            Ok(true)
        })?;
        if !published {
            continue;
        }
        at(TrimPoint::AfterPublish { attempt });
        let recovered_tail_bytes = copy_late_tail(&mut file, opened.len(), path, settle)?;
        drop(exclusive);
        return Ok(MetricsTrim::Trimmed {
            bytes_before: opened.len(),
            bytes_after: (after.len() as u64).saturating_add(recovered_tail_bytes),
            attempts: attempt,
            recovered_tail_bytes,
            stale_temporaries_removed,
        });
    }
    Ok(MetricsTrim::SkippedConcurrentAppend {
        attempts: max_attempts,
    })
}
