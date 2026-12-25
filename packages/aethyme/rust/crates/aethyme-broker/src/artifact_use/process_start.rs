//! The start identity of a process, which tells reuse of a pid apart.

use super::*;

impl ProcessStartIdentity {
    /// Capture the process start token when the current platform exposes one.
    /// An absent token is recorded as unknown and must not be treated as proof
    /// that a later process with the same PID is the producer.
    pub(crate) fn capture(pid: i32, process_group: i32) -> io::Result<Self> {
        if pid <= 1 || process_group <= 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "invalid artifact producer process identity pid={pid} pgid={process_group}"
                ),
            ));
        }
        let (start_time, start_time_clock) =
            process_start_token(pid).unwrap_or((None, "unavailable"));
        Ok(Self {
            pid,
            process_group,
            start_time,
            start_time_clock: start_time_clock.to_owned(),
        })
    }
}

pub(super) fn classify_process_start_observation(
    expected_start_time: Option<u64>,
    expected_clock: &str,
    observed: io::Result<(Option<u64>, &'static str)>,
) -> ProcessIdentityObservation {
    match (expected_start_time, observed) {
        (Some(expected), Ok((Some(start_time), clock))) if clock == expected_clock => {
            if start_time == expected {
                ProcessIdentityObservation::Same
            } else {
                ProcessIdentityObservation::Reused
            }
        }
        _ => ProcessIdentityObservation::Unknown,
    }
}

pub(super) fn process_start_token(pid: i32) -> io::Result<(Option<u64>, &'static str)> {
    #[cfg(target_os = "macos")]
    {
        if pid <= 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "process ID must be positive",
            ));
        }
        let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        // SAFETY: `info` is a writable buffer of exactly `size` bytes, and
        // proc_pidinfo writes at most `size` bytes into it.
        let written = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                size,
            )
        };
        if written != size {
            return Ok((None, "macos_epoch_microseconds"));
        }
        // SAFETY: the buffer was zero-initialized and then fully written, and
        // proc_bsdinfo is plain integers and byte arrays, valid for any bits.
        let info = unsafe { info.assume_init() };
        let start_time = info
            .pbi_start_tvsec
            .saturating_mul(1_000_000)
            .saturating_add(info.pbi_start_tvusec);
        Ok((Some(start_time), "macos_epoch_microseconds"))
    }
    #[cfg(target_os = "linux")]
    {
        if pid <= 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "process ID must be positive",
            ));
        }
        let stat = match fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(stat) => stat,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok((None, "linux_clock_ticks"));
            }
            Err(error) => return Err(error),
        };
        let tail = stat.rsplit_once(')').map(|(_, tail)| tail).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "malformed Linux process stat")
        })?;
        let start_time = tail
            .split_whitespace()
            .nth(19)
            .and_then(|value| value.parse::<u64>().ok())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "missing Linux process start time",
                )
            })?;
        Ok((Some(start_time), "linux_clock_ticks"))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = pid;
        Ok((None, "unavailable"))
    }
}
