//! Non-blocking probe reads on Windows.

use super::*;

#[cfg(windows)]
pub(super) fn set_probe_nonblocking<R>(_stream: &R) -> io::Result<()> {
    // Windows anonymous pipes are polled with PeekNamedPipe before each read,
    // so the subsequent synchronous read is limited to bytes already ready.
    Ok(())
}

#[cfg(windows)]
pub(super) fn read_probe_stream<R: Read + std::os::windows::io::AsRawHandle>(
    stream: &mut R,
    bytes: &mut Vec<u8>,
    max_stream_bytes: usize,
    deadline: Instant,
) -> io::Result<ProbeStreamRead> {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn PeekNamedPipe(
            pipe: *mut c_void,
            buffer: *mut c_void,
            buffer_size: u32,
            bytes_read: *mut u32,
            total_bytes_available: *mut u32,
            bytes_left_this_message: *mut u32,
        ) -> i32;
    }

    let read_limit = max_stream_bytes
        .checked_add(1)
        .ok_or_else(|| io::Error::other("process output limit overflow"))?;
    let mut chunk = [0_u8; 4096];
    loop {
        if Instant::now() >= deadline {
            return Ok(ProbeStreamRead::Open);
        }
        let remaining = read_limit.saturating_sub(bytes.len());
        if remaining == 0 {
            return Ok(ProbeStreamRead::Open);
        }
        let mut available = 0_u32;
        // SAFETY: the handle is an owned child pipe, and the zero-length
        // buffer asks only for the number of bytes currently available.
        let peeked = unsafe {
            PeekNamedPipe(
                stream.as_raw_handle().cast(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                &mut available,
                std::ptr::null_mut(),
            )
        };
        if peeked == 0 {
            let error = io::Error::last_os_error();
            if matches!(error.raw_os_error(), Some(109 | 232)) {
                return Ok(ProbeStreamRead::Closed);
            }
            return Err(error);
        }
        if available == 0 {
            return Ok(ProbeStreamRead::Open);
        }
        let read_len = chunk
            .len()
            .min(remaining)
            .min(usize::try_from(available).unwrap_or(usize::MAX));
        match stream.read(&mut chunk[..read_len]) {
            Ok(0) => return Ok(ProbeStreamRead::Closed),
            Ok(count) => bytes.extend_from_slice(&chunk[..count]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
}
