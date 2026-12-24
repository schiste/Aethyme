//! Shutting the bridge down with the client.

use super::*;

impl Drop for McpStdioClient {
    fn drop(&mut self) {
        self.stdin.take();
        let deadline = Instant::now() + MCP_BRIDGE_SHUTDOWN_GRACE;
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(10));
                }
                Ok(None) | Err(_) => {
                    // This terminates only the bridge child created above; the
                    // Chau7 application remains owned by the user.
                    crate::warn_unrecorded("terminate Chau7 MCP bridge", self.child.kill());
                    crate::warn_unrecorded("reap Chau7 MCP bridge", self.child.wait());
                    break;
                }
            }
        }
        if let Some(reader) = self.reader.take() {
            crate::warn_unrecorded(
                "join Chau7 MCP response reader",
                reader.join().map_err(|_| "reader thread panicked"),
            );
        }
    }
}
