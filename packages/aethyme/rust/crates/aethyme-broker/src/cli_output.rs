//! Byte accounting for agent-facing CLI output.
//!
//! Agent turns are charged per token, so the size of what a command prints is
//! a real cost — and until it is recorded, nobody can tell which commands are
//! expensive. This repository's `gc plan` reached ~319 KB of stdout, roughly
//! 80k tokens for a decision expressible in six lines, and it went unnoticed
//! because `command-metrics.jsonl` recorded duration and exit status but not
//! size. `gates affected` is the explicit read-only exception that records
//! phase timings by default so stalls can be localized; other inspection
//! commands remain telemetry-free unless output measurement is opted in.
//!
//! Counting happens at the single emission point [`out!`] rather than by
//! wrapping the process's stdout, so the number is exact for everything the
//! CLI prints and never includes output produced by a child process the
//! broker merely forwards.

use std::cell::Cell;
use std::io::{self, Write};
use std::sync::atomic::{AtomicU64, Ordering};

mod counts;
mod outcomes;
mod writes;

pub(crate) use counts::emitted_bytes_since;
pub(crate) use counts::emitted_since;
pub(crate) use counts::process_emitted_bytes;
pub(crate) use counts::snapshot;
pub(crate) use outcomes::failed_since;
pub(crate) use outcomes::output_attempted_since;
use outcomes::record_failure;
use outcomes::record_success;
pub(crate) use writes::exit_code_after_output;
pub(crate) use writes::write_line;
#[cfg(test)]
pub(crate) use writes::write_line_and_record;

static EMITTED: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct OutputSnapshot {
    emitted_bytes: u64,
    write_failures: u64,
}

thread_local! {
    static INVOCATION_OUTPUT: Cell<OutputSnapshot> = const {
        Cell::new(OutputSnapshot {
            emitted_bytes: 0,
            write_failures: 0,
        })
    };
}

/// `println!`-like output; fully written lines count their bytes and newline.
macro_rules! out {
    () => {{
        $crate::cli_output::write_line("");
    }};
    ($($arg:tt)*) => {{
        let rendered = format!($($arg)*);
        $crate::cli_output::write_line(&rendered);
    }};
}

pub(crate) use out;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_line_records_complete_bytes_and_newlines() {
        let before = snapshot();
        let mut output = Vec::new();
        write_line_and_record(&mut output, "hello");
        assert_eq!(emitted_bytes_since(before), 6, "5 bytes plus the newline");
        write_line_and_record(&mut output, "a-12");
        assert_eq!(emitted_bytes_since(before), 6 + 5, "a-12 plus its newline");
        write_line_and_record(&mut output, "");
        assert_eq!(
            emitted_bytes_since(before),
            6 + 5 + 1,
            "a bare newline still costs a byte"
        );
        assert_eq!(output, b"hello\na-12\n\n");
    }

    #[test]
    fn a_failed_stdout_write_is_recorded_without_counting_bytes() {
        struct BrokenPipe;
        impl Write for BrokenPipe {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let before = snapshot();
        write_line_and_record(&mut BrokenPipe, "report");
        assert!(failed_since(before));
        assert!(!emitted_since(before));
        assert_eq!(emitted_bytes_since(before), 0);
        assert!(output_attempted_since(before));
        assert_eq!(
            exit_code_after_output(before, crate::exit_status::SUCCESS),
            crate::exit_status::ENVIRONMENT
        );
        assert_eq!(
            exit_code_after_output(before, crate::exit_status::REFUSED),
            crate::exit_status::REFUSED
        );
    }

    #[test]
    fn a_partial_stdout_write_is_recorded_as_an_output_attempt() {
        struct PrefixThenBrokenPipe {
            bytes: Vec<u8>,
            first_write: bool,
        }

        impl Write for PrefixThenBrokenPipe {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if self.first_write {
                    self.first_write = false;
                    let count = bytes.len().min(4);
                    self.bytes.extend_from_slice(&bytes[..count]);
                    Ok(count)
                } else {
                    Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
                }
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let before = snapshot();
        let mut writer = PrefixThenBrokenPipe {
            bytes: Vec::new(),
            first_write: true,
        };
        write_line_and_record(&mut writer, "report");

        assert_eq!(writer.bytes, b"repo");
        assert!(failed_since(before));
        assert!(output_attempted_since(before));
        assert!(!emitted_since(before));
        assert_eq!(emitted_bytes_since(before), 0);
    }
}
