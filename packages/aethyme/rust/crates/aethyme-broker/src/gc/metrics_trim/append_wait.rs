//! Appending under a bounded wait.

use super::*;

pub(super) fn append_command_metric_line_waiting(
    main_root: &Path,
    path: &Path,
    line: &[u8],
    wait: Duration,
) -> bool {
    // A repository can commit `.aethyme` or `.aethyme/logs` as a symlink, or
    // the log itself: refuse to append through any of them (CWE-59).
    if !metrics_directories_are_real(main_root) {
        crate::phase_telemetry::add("command_metrics_unsafe_path_skipped", Duration::ZERO);
        return false;
    }
    // Held until `lock` closes at the end of this function.
    let lock = open_command_metrics_lock(main_root).ok();
    let locked = lock.as_ref().is_some_and(|file| wait_shared(file, wait));
    match open_metrics_log_nofollow(path) {
        Ok(mut file) => {
            let _ = file.write_all(line);
        }
        Err(_) => {
            crate::phase_telemetry::add("command_metrics_unsafe_path_skipped", Duration::ZERO)
        }
    }
    locked
}

/// `.aethyme` and `.aethyme/logs` exist as real directories, not symlinks.
/// A missing one passes: the writer creates it, and creation never follows.
pub(crate) fn metrics_directories_are_real(main_root: &Path) -> bool {
    [".aethyme", ".aethyme/logs"].iter().all(|relative| {
        match std::fs::symlink_metadata(main_root.join(relative)) {
            Ok(metadata) => metadata.file_type().is_dir(),
            Err(error) => error.kind() == io::ErrorKind::NotFound,
        }
    })
}

/// Open the log for append without following a symlink, and only when it is
/// a regular file.
pub(super) fn open_metrics_log_nofollow(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other(
            "command metrics log is not a regular file",
        ));
    }
    Ok(file)
}
