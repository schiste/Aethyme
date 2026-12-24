use super::*;

/// A server process owned by one front-door session. Dropping it closes the
/// server's stdin and stops its whole process group.
pub(super) struct SessionProcess {
    pub(super) child: Option<Child>,
    pub(super) stdin: Option<ChildStdin>,
    /// Counts this process against its server's private-fallback cap.
    pub(super) _slot: Option<PrivateSlot>,
}

/// One live private fallback process of a server; frees its place when the
/// session's process is dropped.
pub(super) struct PrivateSlot(pub(super) Arc<AtomicUsize>);

impl Drop for PrivateSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Write for SessionProcess {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        match self.stdin.as_mut() {
            Some(stdin) => stdin.write(buffer),
            None => Err(io::ErrorKind::BrokenPipe.into()),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self.stdin.as_mut() {
            Some(stdin) => stdin.flush(),
            None => Ok(()),
        }
    }
}
