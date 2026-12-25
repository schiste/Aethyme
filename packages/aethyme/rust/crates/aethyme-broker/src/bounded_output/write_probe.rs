//! Writing a probe's stream.

use super::*;

#[cfg(unix)]
pub(super) enum WriteProbeStreamRead {
    Open,
    Closed,
    OutputLimit,
}

#[cfg(unix)]
pub(super) fn write_probe_stream<R: Read, W: Write>(
    stream: &mut R,
    writer: &mut W,
    written: &mut u64,
    max_bytes: u64,
    deadline: Instant,
) -> io::Result<WriteProbeStreamRead> {
    let mut chunk = [0_u8; 4096];
    loop {
        if Instant::now() >= deadline {
            return Ok(WriteProbeStreamRead::Open);
        }
        let remaining = max_bytes.saturating_sub(*written);
        let read_len = usize::try_from(remaining.saturating_add(1).min(chunk.len() as u64))
            .map_err(|_| io::Error::other("process stdout read bound overflow"))?;
        match stream.read(&mut chunk[..read_len]) {
            Ok(0) => return Ok(WriteProbeStreamRead::Closed),
            Ok(count) => {
                let allowed = usize::try_from(remaining.min(count as u64))
                    .map_err(|_| io::Error::other("process stdout byte count overflow"))?;
                if allowed > 0 {
                    writer.write_all(&chunk[..allowed])?;
                    *written = written
                        .checked_add(allowed as u64)
                        .ok_or_else(|| io::Error::other("process stdout byte count overflow"))?;
                }
                if count > allowed {
                    return Ok(WriteProbeStreamRead::OutputLimit);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                return Ok(WriteProbeStreamRead::Open);
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
}

#[cfg(not(unix))]
pub(crate) fn output_limited_in_owned_group(
    _command: &mut Command,
    _budget: Duration,
    _max_stream_bytes: usize,
) -> io::Result<LimitedOutput> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "owned process-group probes are unavailable on this platform",
    ))
}

#[cfg(not(unix))]
pub(crate) fn output_limited_in_owned_group_until_matched(
    _command: &mut Command,
    _budget: Duration,
    _max_stream_bytes: usize,
    _matched: &mut dyn FnMut(&[u8]) -> bool,
) -> io::Result<OwnedGroupEnd> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "owned process-group probes are unavailable on this platform",
    ))
}

#[cfg(not(unix))]
pub(crate) fn output_limited_in_owned_group_until(
    _command: &mut Command,
    _budget: Duration,
    _max_stream_bytes: usize,
    _stop: &mut dyn FnMut() -> bool,
    _partial: &mut PartialOutput,
) -> io::Result<Option<LimitedOutput>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "owned process-group probes are unavailable on this platform",
    ))
}
