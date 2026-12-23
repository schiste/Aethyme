//! One front-door session's hold on a hub socket.
//!
//! A session has two handles to the same socket: the writer, and the clone a
//! reader thread blocks on. Dropping the writer alone leaves the clone open,
//! so the hub never learns that the agent left: the reader thread, the hub's
//! client and five descriptors stay for every session ever opened, until
//! both processes run out of descriptors and refuse everyone.

use std::io::{self, BufRead, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;

use super::front_door::StdioChannel;

/// The writing half; dropping it ends the connection for every handle.
struct HubWriter(UnixStream);

impl Write for HubWriter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.0.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl Drop for HubWriter {
    fn drop(&mut self) {
        // Already closed by the hub is fine.
        let _closed = self.0.shutdown(Shutdown::Both);
    }
}

impl StdioChannel {
    /// A channel over a socket: when its writer goes, so does the connection,
    /// and a reader blocked on `reader` returns.
    pub(super) fn over_socket(stream: UnixStream, reader: Box<dyn BufRead + Send>) -> Self {
        Self {
            writer: Box::new(HubWriter(stream)),
            reader,
        }
    }
}
