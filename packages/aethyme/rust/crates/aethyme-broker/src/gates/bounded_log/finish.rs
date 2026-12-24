//! Finishing and syncing the log.

use super::*;

impl BoundedGateLog {
    pub(crate) fn finish(&mut self) -> CaptureSummary {
        if self.finished {
            return CaptureSummary {
                output_bytes: self.output_bytes,
                incomplete: self.write_error.is_some(),
            };
        }
        self.finished = true;
        self.flush_prefix_buffer();
        let truncated = self.output_bytes > self.output_prefix_bytes as u64;
        if truncated && self.write_error.is_none() {
            let tail_bytes = self.tail.len();
            let omitted = self
                .output_bytes
                .saturating_sub(self.output_prefix_bytes as u64)
                .saturating_sub(tail_bytes as u64);
            let mut footer = format!(
                "\naethyme: {} output capture truncated; observed {} bytes; retained {} prefix and {} tail bytes; omitted {} middle bytes\n",
                self.output_kind, self.output_bytes, self.output_prefix_bytes, tail_bytes, omitted
            );
            let matched = self.matcher.matched_patterns();
            if !matched.is_empty() {
                footer.push_str("aethyme: classifier evidence observed in complete ");
                footer.push_str(self.output_kind);
                footer.push_str(" stream: ");
                footer.push_str(&matched.join("; "));
                footer.push('\n');
            }
            if self.matcher.saw_test_timeout_text() {
                footer.push_str("aethyme: test timeout text observed in complete ");
                footer.push_str(self.output_kind);
                footer.push_str(" stream\n");
            }
            footer.truncate(footer.len().min(FOOTER_RESERVE_BYTES));
            self.try_write_file_bytes(footer.as_bytes());
            // The reserved space guarantees the complete tail fits unless an
            // earlier filesystem error made capture incomplete.
            if self.write_error.is_none() {
                let tail = self.tail.iter().copied().collect::<Vec<_>>();
                self.try_write_file_bytes(&tail);
            }
        }
        if self.write_error.is_none()
            && let Err(error) = self.file.flush()
        {
            self.write_error = Some(error.to_string());
        }
        CaptureSummary {
            output_bytes: self.output_bytes,
            incomplete: self.write_error.is_some(),
        }
    }

    pub(crate) fn append_note_after_finish(&mut self, bytes: &[u8]) {
        if !self.finished {
            self.write_note(bytes);
            return;
        }
        let reserve = FINAL_NOTE_RESERVE_BYTES.min(bytes.len());
        self.try_write_file_bytes(&bytes[..reserve]);
    }

    pub(crate) fn write_error(&self) -> Option<&str> {
        self.write_error.as_deref()
    }

    pub(crate) fn sync_data(&mut self) -> io::Result<()> {
        self.flush_prefix_buffer();
        if let Some(error) = &self.write_error {
            return Err(io::Error::other(error.clone()));
        }
        self.file.sync_data()
    }
}
