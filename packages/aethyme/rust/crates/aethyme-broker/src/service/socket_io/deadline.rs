//! Performing socket I/O before a deadline.

use super::*;

impl<'a> DeadlineIo<'a> {
    pub(in super::super) fn new(stream: &'a UnixStream, timeout: Duration) -> io::Result<Self> {
        stream.set_nonblocking(true)?;
        Ok(Self {
            stream,
            deadline: Instant::now() + timeout,
        })
    }

    pub(super) fn perform(
        &self,
        readiness: i16,
        mut operation: impl FnMut() -> isize,
    ) -> io::Result<usize> {
        loop {
            let remaining = self
                .deadline
                .checked_duration_since(Instant::now())
                .filter(|remaining| !remaining.is_zero())
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::TimedOut, "service frame deadline expired")
                })?;
            let result = operation();
            if result >= 0 {
                return Ok(result as usize);
            }
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            if error.kind() != io::ErrorKind::WouldBlock {
                return Err(error);
            }
            let mut descriptor = libc::pollfd {
                fd: self.stream.as_raw_fd(),
                events: readiness,
                revents: 0,
            };
            let timeout = (remaining.as_millis() + 1).min(i32::MAX as u128) as i32;
            // SAFETY: descriptor is one valid initialized pollfd for this call.
            let result = unsafe { libc::poll(&mut descriptor, 1, timeout) };
            if result < 0 {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::Interrupted {
                    return Err(error);
                }
            }
            // Recheck the absolute deadline and retry nonblocking I/O, including
            // after hangup: a closed peer can leave a complete buffered frame.
        }
    }
}
