//! Keeping the control channel alive while a command runs.

use super::*;

/// What a ping found at the other end of the control channel.
#[cfg(unix)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ping {
    /// The helper can still read.
    Delivered,
    /// The helper closed its end. It writes its last frame before it exits, so
    /// that frame may still wait to be read: this alone says nothing about the
    /// command.
    PeerClosed,
}

/// Ping the helper. A closed peer is an answer, not a failure: a helper that
/// reported a finished command and exited between two reads looks the same.
#[cfg(unix)]
pub(super) fn ping_helper(
    stream: &mut std::os::unix::net::UnixStream,
    deadline: std::time::Instant,
) -> io::Result<Ping> {
    match write_frame_until(stream, &ParentFrameRef::Ping, deadline) {
        Ok(()) => Ok(Ping::Delivered),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset
            ) =>
        {
            Ok(Ping::PeerClosed)
        }
        Err(error) => Err(error),
    }
}
