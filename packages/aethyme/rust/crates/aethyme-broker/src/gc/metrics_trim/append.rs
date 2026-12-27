//! Appending a command metric row.

use super::*;

/// Watch the replaced inode for `settle` and copy what an unlocked writer
/// appended there into the new file, in order. `copied` is how much of it
/// the trim read. While settling only whole lines are copied, so a row being
/// written is not split; whatever remains when the period ends is copied as
/// written, even without a final newline, rather than dropped.
pub(super) fn copy_late_tail(
    replaced: &mut File,
    mut copied: u64,
    path: &Path,
    settle: Duration,
) -> io::Result<u64> {
    let deadline = Instant::now() + settle;
    let mut recovered = 0_u64;
    loop {
        let settled = Instant::now() >= deadline;
        let length = replaced.metadata()?.len();
        if length > copied {
            replaced.seek(SeekFrom::Start(copied))?;
            let mut tail = Vec::new();
            let mut reader = Read::take(&mut *replaced, length - copied);
            reader.read_to_end(&mut tail)?;
            let whole = match tail.iter().rposition(|byte| *byte == b'\n') {
                _ if settled => tail.len(),
                Some(index) => index + 1,
                None => 0,
            };
            if whole > 0 {
                append_nofollow(path)?.write_all(&tail[..whole])?;
                copied = copied.saturating_add(whole as u64);
                recovered = recovered.saturating_add(whole as u64);
            }
        }
        if settled {
            return Ok(recovered);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        std::thread::sleep(LOCK_POLL.min(remaining));
    }
}

pub(super) fn append_nofollow(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    options.open(path)
}

/// Append one metric row under the shared append lock, and say whether the
/// lock was held. Best effort, like the metric itself: a lock that cannot be
/// opened or stays busy past [`APPEND_LOCK_WAIT`] degrades to the unlocked
/// append older binaries do.
pub(crate) fn append_command_metric_line(main_root: &Path, path: &Path, line: &[u8]) -> bool {
    append_command_metric_line_waiting(main_root, path, line, APPEND_LOCK_WAIT)
}

/// [`append_command_metric_line`] with a shorter bound on the lock wait, for
/// a writer that has its own deadline (an interrupted command flushing its
/// row before it dies).
pub(crate) fn append_command_metric_line_within(
    main_root: &Path,
    path: &Path,
    line: &[u8],
    wait: Duration,
) -> bool {
    append_command_metric_line_waiting(main_root, path, line, wait.min(APPEND_LOCK_WAIT))
}
