//! Flushing the prefix to the file.

use super::*;

impl BoundedGateLog {
    pub(super) fn flush_prefix_buffer(&mut self) {
        if self.prefix_buffer.is_empty() || self.write_error.is_some() {
            self.prefix_buffer.clear();
            return;
        }
        let bytes = std::mem::take(&mut self.prefix_buffer);
        self.try_write_file_bytes(&bytes);
        self.prefix_buffer = Vec::with_capacity(WRITE_BUFFER_BYTES);
    }

    pub(super) fn try_write_file_bytes(&mut self, bytes: &[u8]) {
        if bytes.is_empty() || self.write_error.is_some() {
            return;
        }
        let room = self.max_log_bytes.saturating_sub(self.file_bytes);
        let keep = bytes.len().min(room);
        if keep == 0 {
            return;
        }
        match self.file.write_all(&bytes[..keep]) {
            Ok(()) => self.file_bytes = self.file_bytes.saturating_add(keep),
            Err(error) => self.write_error = Some(error.to_string()),
        }
    }

    pub(super) fn write_file_bytes(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.len() > self.max_log_bytes.saturating_sub(self.file_bytes) {
            return Err(io::Error::other("bounded gate log header exceeds file cap"));
        }
        self.file.write_all(bytes)?;
        self.file_bytes = self.file_bytes.saturating_add(bytes.len());
        Ok(())
    }
}
