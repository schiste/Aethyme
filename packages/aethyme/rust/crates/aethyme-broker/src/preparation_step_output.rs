//! The last bytes of each preparation step's output, kept for diagnosis.
//!
//! A step's stdout and stderr used to go straight to the terminal of whoever
//! ran `prepare` and nowhere else, so a failed or interrupted install could
//! not be attributed from any log. Each stream now passes through a pipe: the
//! bytes are forwarded to the broker's own stdout and stderr as before (both
//! to stderr when stdout is kept for a JSON report, [`Forward`]), and
//! the last [`TAIL_BYTES`] of each are kept. After every step the tails are
//! written to one bounded log ([`LOG_MAX_BYTES`]) in the session's scratch
//! directory, which is retired with the session, or beside the session's
//! preparation record when it has none. Failure messages name the log.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

#[path = "preparation_step_output/capture.rs"]
mod capture;
#[path = "preparation_step_output/log.rs"]
mod log;
#[path = "preparation_step_output/tail.rs"]
mod tail;

pub(crate) use capture::Capture;
pub(crate) use capture::Forward;
pub(crate) use capture::StepOutput;
pub(crate) use capture::start;
pub(crate) use log::bounded_log;
pub(crate) use log::log_path;
pub(crate) use log::render_section;
pub(crate) use log::write_log;
pub(crate) use tail::Tail;

/// Bytes kept from the end of each stream of one step.
pub(crate) const TAIL_BYTES: usize = 16 * 1024;

/// The log's largest size; the oldest steps' sections are dropped first.
pub(crate) const LOG_MAX_BYTES: usize = 64 * 1024;

/// The log's name in the session's scratch directory.
pub(crate) const LOG_FILE: &str = "preparation-output.log";

/// How long a finished step waits for its streams to drain. A descendant
/// that keeps the pipe open does not hold the preparation up.
const DRAIN_GRACE: Duration = Duration::from_secs(2);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tail_keeps_the_last_bytes_and_knows_it_dropped_some() {
        let mut tail = Tail::new(8);
        tail.push(b"abc");
        assert_eq!(tail.contents(), b"abc");
        assert!(!tail.truncated());
        tail.push(b"defghij");
        assert_eq!(tail.contents(), b"cdefghij");
        assert!(tail.truncated());
        tail.push(b"0123456789ABCDEF");
        assert_eq!(tail.contents(), b"89ABCDEF");
    }

    #[test]
    fn the_log_drops_whole_old_sections_first() {
        let output = StepOutput {
            stdout: b"installed 1200 packages".to_vec(),
            stdout_truncated: false,
            stderr: b"ERR_PNPM_ENOSPC".to_vec(),
            stderr_truncated: true,
        };
        let first = render_section("deps", "failed", &output);
        assert!(
            first.starts_with("=== step \"deps\": failed ===\n"),
            "{first}"
        );
        assert!(first.contains("--- stderr (last 15 bytes) ---\nERR_PNPM_ENOSPC\n"));
        let second = render_section("build", "ok", &StepOutput::default());
        let log = bounded_log(&first, &second, second.len() + 1);
        assert_eq!(log, second, "the older section went whole");
        let both = bounded_log(&first, &second, 10_000);
        assert_eq!(both, format!("{first}{second}"));
        let cut = bounded_log("", &"é".repeat(100), 51);
        assert!(cut.len() <= 51 && cut.chars().all(|c| c == 'é'));
    }

    #[test]
    fn the_log_lives_in_the_scratch_directory_when_there_is_one() {
        let main = Path::new("/repo");
        assert_eq!(
            log_path(Some(Path::new("/scratch")), main, 7),
            Path::new("/scratch").join(LOG_FILE)
        );
        assert_eq!(
            log_path(None, main, 7),
            Path::new("/repo/.aethyme/run/preparation/session-7.output.log")
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_child_writing_to_the_pipes_is_captured() {
        let (capture, ends) = start(Forward::Stdout).unwrap();
        let status = std::process::Command::new("sh")
            .args(["-c", "printf out; printf err >&2"])
            .stdout(ends.stdout)
            .stderr(ends.stderr)
            .status()
            .unwrap();
        assert!(status.success());
        let output = capture.finish();
        assert_eq!(output.stdout, b"out");
        assert_eq!(output.stderr, b"err");
    }

    #[test]
    fn the_log_is_written_whole() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("nested").join(LOG_FILE);
        write_log(&path, "first").unwrap();
        write_log(&path, "second").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "second");
    }
}
