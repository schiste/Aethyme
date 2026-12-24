//! Writing headers, notes and output.

use super::*;

impl BoundedGateLog {
    pub(crate) fn write_header(&mut self, bytes: &[u8]) -> io::Result<()> {
        const TRUNCATED: &[u8] = b"aethyme: gate log header truncated at 64 KiB\n";
        let remaining = MAX_HEADER_BYTES.saturating_sub(self.header_bytes);
        let truncated = bytes.len() > remaining;
        let keep = if truncated {
            remaining.saturating_sub(TRUNCATED.len()).min(bytes.len())
        } else {
            bytes.len()
        };
        self.write_file_bytes(&bytes[..keep])?;
        self.header_bytes += keep;
        if truncated {
            let marker_bytes = remaining.saturating_sub(keep).min(TRUNCATED.len());
            self.write_file_bytes(&TRUNCATED[..marker_bytes])?;
            self.header_bytes += marker_bytes;
        }
        Ok(())
    }

    /// Append a bounded broker diagnostic while the child may still be alive.
    pub(crate) fn write_note(&mut self, bytes: &[u8]) {
        self.flush_prefix_buffer();
        if self.write_error.is_some() || self.note_bytes >= MAX_NOTE_BYTES {
            return;
        }
        let available = MAX_NOTE_BYTES - self.note_bytes;
        let keep = bytes.len().min(available);
        self.try_write_file_bytes(&bytes[..keep]);
        self.note_bytes += keep;
    }

    pub(in super::super) fn record_output(&mut self, bytes: &[u8]) {
        self.output_bytes = self.output_bytes.saturating_add(bytes.len() as u64);
        self.matcher.feed(bytes);
        let mut overflow = bytes;
        if self.write_error.is_none() {
            let output_room = self
                .prefix_budget_bytes
                .saturating_sub(self.output_prefix_bytes);
            let keep = bytes.len().min(output_room);
            if keep > 0 {
                self.prefix_buffer.extend_from_slice(&bytes[..keep]);
                self.output_prefix_bytes += keep;
                overflow = &bytes[keep..];
                if self.prefix_buffer.len() >= WRITE_BUFFER_BYTES {
                    self.flush_prefix_buffer();
                }
            }
        }
        if !overflow.is_empty() {
            self.push_tail(overflow);
        }
    }

    fn push_tail(&mut self, bytes: &[u8]) {
        if bytes.len() >= MAX_TAIL_BYTES {
            self.tail.clear();
            self.tail.extend(&bytes[bytes.len() - MAX_TAIL_BYTES..]);
            return;
        }
        self.tail.extend(bytes.iter().copied());
        while self.tail.len() > MAX_TAIL_BYTES {
            self.tail.pop_front();
        }
    }
}
