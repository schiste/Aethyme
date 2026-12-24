//! Draining a gate's pipes.

use super::*;

#[cfg(unix)]
pub(crate) fn set_nonblocking<R: AsRawFd>(reader: &R) -> io::Result<()> {
    let fd = reader.as_raw_fd();
    // SAFETY: fcntl reads and updates flags on this live pipe descriptor.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: O_NONBLOCK ensures a readiness race cannot leave the worker
    // stuck in read after the bounded drain deadline.
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(unix))]
pub(crate) fn set_nonblocking<R>(_reader: &R) -> io::Result<()> {
    Err(unsupported_pipe_capture())
}

#[cfg(unix)]
pub(crate) fn drain_pipe<R: Read + AsRawFd + Send + 'static>(
    mut reader: R,
    collector: Arc<Mutex<BoundedGateLog>>,
    stop: Arc<AtomicBool>,
    first_output_ms: Arc<AtomicI64>,
    drain_failed: Arc<AtomicBool>,
    drain_error: Arc<Mutex<Option<String>>>,
    started: Instant,
) -> io::Result<()> {
    let fd = reader.as_raw_fd();
    let mut buffer = [0u8; READ_BUFFER_BYTES];
    loop {
        if stop.load(Ordering::Acquire) {
            return Ok(());
        }
        let mut pollfd = libc::pollfd {
            fd,
            events: libc::POLLIN | libc::POLLHUP | libc::POLLERR,
            revents: 0,
        };
        // SAFETY: poll receives a valid pointer to one initialized pollfd.
        let polled = unsafe { libc::poll(&mut pollfd, 1, POLL_INTERVAL_MS) };
        if polled < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            record_drain_error(&drain_failed, &drain_error, &error);
            return Err(error);
        }
        if polled == 0 {
            continue;
        }
        loop {
            if stop.load(Ordering::Acquire) {
                return Ok(());
            }
            match reader.read(&mut buffer) {
                Ok(0) => return Ok(()),
                Ok(count) => {
                    first_output_ms
                        .compare_exchange(
                            -1,
                            started.elapsed().as_millis().min(i64::MAX as u128) as i64,
                            Ordering::AcqRel,
                            Ordering::Acquire,
                        )
                        .unwrap_or_else(|recorded| recorded);
                    let mut state = collector
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    state.record_output(&buffer[..count]);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => {
                    record_drain_error(&drain_failed, &drain_error, &error);
                    return Err(error);
                }
            }
        }
    }
}

#[cfg(not(unix))]
pub(crate) fn drain_pipe<R: Read + Send + 'static>(
    _reader: R,
    _collector: Arc<Mutex<BoundedGateLog>>,
    _stop: Arc<AtomicBool>,
    _first_output_ms: Arc<AtomicI64>,
    drain_failed: Arc<AtomicBool>,
    drain_error: Arc<Mutex<Option<String>>>,
    _started: Instant,
) -> io::Result<()> {
    let error = unsupported_pipe_capture();
    record_drain_error(&drain_failed, &drain_error, &error);
    Err(error)
}
