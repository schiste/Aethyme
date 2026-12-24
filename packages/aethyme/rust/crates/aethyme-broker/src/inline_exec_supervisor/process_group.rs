//! Descriptors and waiting for a group to be gone.

use super::*;

#[cfg(unix)]
pub(super) fn close_unrelated_descriptors(control_fd: RawFd) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    let directory = "/proc/self/fd";
    #[cfg(target_os = "macos")]
    let directory = "/dev/fd";
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    return Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "inline helper supports only macOS and Linux descriptor enumeration",
    ));

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let mut entries = std::fs::read_dir(directory)?;
        let mut descriptors = Vec::new();
        for entry in entries.by_ref() {
            let entry = entry?;
            if let Some(number) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<RawFd>().ok())
                && number > 2
                && number != control_fd
            {
                descriptors.push(number);
            }
        }
        // Drop the directory stream before closing its descriptor numbers; its
        // own number may have appeared in the enumeration and is now harmless.
        drop(entries);
        descriptors.sort_unstable();
        descriptors.dedup();
        for descriptor in descriptors {
            // SAFETY: the enumerated descriptor was open in this single-threaded
            // helper. No other code opens descriptors during this close loop.
            if unsafe { libc::close(descriptor) } != 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() != Some(libc::EBADF) {
                    return Err(error);
                }
            }
        }
        Ok(())
    }
}

#[cfg(unix)]
pub(super) fn wait_process_group_absent(process_group: i32) -> Result<(), String> {
    wait_process_group_absent_with_probe(GROUP_EXIT_TIMEOUT, || {
        // SAFETY: signal zero only probes existence and permission. The parent
        // never sends a signal to the group after waiting for its helper.
        if unsafe { libc::killpg(process_group, 0) } == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    })
}

#[cfg(unix)]
pub(super) fn wait_process_group_absent_with_probe(
    timeout: std::time::Duration,
    mut probe: impl FnMut() -> io::Result<()>,
) -> Result<(), String> {
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + timeout;
    loop {
        let pending_error = match probe() {
            Err(error) if error.raw_os_error() == Some(libc::ESRCH) => return Ok(()),
            // Darwin can report EPERM while an existing group contains only
            // exiting/zombie members. Retry within the same cleanup deadline;
            // permission denial is never itself evidence that the group is gone.
            Err(error) if error.raw_os_error() == Some(libc::EPERM) => Some(error),
            Err(error) => {
                return Err(format!(
                    "cannot verify helper process-group cleanup: {error}"
                ));
            }
            Ok(()) => None,
        };
        let now = Instant::now();
        if now >= deadline {
            return Err(match pending_error {
                Some(error) => {
                    format!("cannot verify helper process-group cleanup before deadline: {error}")
                }
                None => "helper process group remained present after cleanup deadline".into(),
            });
        }
        std::thread::sleep(Duration::from_millis(20).min(deadline - now));
    }
}
