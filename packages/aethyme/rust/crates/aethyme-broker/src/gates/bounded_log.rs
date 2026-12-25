//! Bounded disk capture for gate stdout/stderr.
//!
//! The collector retains an output prefix and a rolling tail. It keeps only a
//! fixed-size tail and classifier state in memory, while continuing to drain
//! both pipes after the on-disk prefix is full.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read, Seek, Write};
#[cfg(unix)]
use std::os::fd::AsRawFd;
use std::path::Path;
#[cfg(unix)]
use std::sync::atomic::Ordering;
use std::sync::atomic::{AtomicBool, AtomicI64};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

mod automaton;
mod drain;
mod drain_errors;
mod finish;
mod flush;
mod header;
mod matcher;
mod open;
mod write;

#[cfg(test)]
use automaton::DFA_COLUMNS;
#[cfg(test)]
use automaton::MAX_DFA_STATES;
#[cfg(test)]
use automaton::MAX_TEST_TIMEOUT_DFA_STATES;
use automaton::classifier_dfa;
use automaton::non_cacheable_test_timeout_dfa;
#[cfg(unix)]
pub(crate) use drain::drain_pipe;
#[cfg(not(unix))]
pub(crate) use drain::drain_pipe;
#[cfg(unix)]
pub(crate) use drain::set_nonblocking;
#[cfg(not(unix))]
pub(crate) use drain::set_nonblocking;
use drain_errors::record_drain_error;
#[cfg(not(unix))]
use drain_errors::unsupported_pipe_capture;
pub(crate) use header::bounded_json;
use matcher::PatternMatcher;
pub(crate) use open::BoundedGateLog;

pub(crate) const MAX_LOG_BYTES: u64 = 4 * 1024 * 1024;

pub(crate) const AGENT_LOG_MAX_BYTES: u64 = 16 * 1024 * 1024;

pub(crate) const PIPE_DRAIN_GRACE: Duration = Duration::from_secs(2);

pub(crate) const MAX_HEADER_BYTES: usize = 64 * 1024;

const MAX_NOTE_BYTES: usize = 16 * 1024;

const MAX_TAIL_BYTES: usize = 512 * 1024;

const FOOTER_RESERVE_BYTES: usize = 4 * 1024;

const FINAL_NOTE_RESERVE_BYTES: usize = 2 * 1024;

#[cfg(test)]
const PREFIX_BUDGET_BYTES: usize = MAX_LOG_BYTES as usize
    - MAX_HEADER_BYTES
    - MAX_NOTE_BYTES
    - MAX_TAIL_BYTES
    - FOOTER_RESERVE_BYTES
    - FINAL_NOTE_RESERVE_BYTES;

const WRITE_BUFFER_BYTES: usize = 32 * 1024;

#[cfg(unix)]
const READ_BUFFER_BYTES: usize = 8 * 1024;

#[cfg(unix)]
const POLL_INTERVAL_MS: i32 = 50;

const NON_CACHEABLE_TEST_TIMEOUT_PATTERNS: &[&str] =
    &["timed out", "timeout exceeded", "command timed out"];

const TEST_TIMEOUT_EVIDENCE_MARKER: &[u8] = b"aethyme: test timeout text observed in complete ";

const CLASSIFIER_PATTERNS: &[&str] = &[
    "no space left on device",
    "database is locked",
    "resource busy",
    "resource temporarily unavailable",
    "text file busy",
    "too many open files",
    ".fingerprint",
    "target/debug",
    "target/release",
    ".rlib",
    "build directory",
    "extern location",
    "no such file or directory",
    "failed to lock",
    "failed to acquire",
    "failed to rename",
    "failed to remove",
    "failed to write",
    "file exists",
    ": command not found",
    "command not found",
    "not found on path",
    "executable file not found",
    "permission denied",
    "cannot execute",
    "could not compile",
];

pub(crate) fn has_test_timeout_text(path: &Path) -> bool {
    let Ok(mut bytes) = std::fs::read(path) else {
        return false;
    };
    bytes.make_ascii_lowercase();

    NON_CACHEABLE_TEST_TIMEOUT_PATTERNS.iter().any(|pattern| {
        bytes
            .windows(pattern.len())
            .any(|window| window == pattern.as_bytes())
    }) || bytes
        .windows(TEST_TIMEOUT_EVIDENCE_MARKER.len())
        .any(|window| window == TEST_TIMEOUT_EVIDENCE_MARKER)
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct CaptureSummary {
    pub output_bytes: u64,
    pub incomplete: bool,
}

#[cfg(test)]
mod classifier_tests {
    use super::{
        CLASSIFIER_PATTERNS, DFA_COLUMNS, MAX_DFA_STATES, MAX_TEST_TIMEOUT_DFA_STATES,
        NON_CACHEABLE_TEST_TIMEOUT_PATTERNS, PatternMatcher, classifier_dfa,
        non_cacheable_test_timeout_dfa,
    };

    fn oracle_mask(input: &[u8]) -> u64 {
        let lowered: Vec<u8> = input.iter().map(u8::to_ascii_lowercase).collect();
        CLASSIFIER_PATTERNS
            .iter()
            .enumerate()
            .fold(0u64, |mask, (index, pattern)| {
                let needle = pattern.as_bytes();
                if lowered.windows(needle.len()).any(|window| window == needle) {
                    mask | (1u64 << index)
                } else {
                    mask
                }
            })
    }

    fn matcher_mask_with_chunks(input: &[u8], chunks: &[usize]) -> u64 {
        let mut matcher = PatternMatcher::default();
        let mut offset = 0usize;
        for chunk in chunks {
            let end = offset.saturating_add(*chunk).min(input.len());
            matcher.feed(&input[offset..end]);
            offset = end;
        }
        matcher.feed(&input[offset..]);
        let matched = matcher.matched_patterns();
        CLASSIFIER_PATTERNS
            .iter()
            .enumerate()
            .fold(0u64, |mask, (index, pattern)| {
                if matched.contains(pattern) {
                    mask | (1u64 << index)
                } else {
                    mask
                }
            })
    }

    fn alternating_case(pattern: &str) -> Vec<u8> {
        pattern
            .bytes()
            .enumerate()
            .map(|(index, byte)| {
                if index % 2 == 0 {
                    byte.to_ascii_uppercase()
                } else {
                    byte.to_ascii_lowercase()
                }
            })
            .collect()
    }

    #[test]
    fn dfa_stays_within_the_fixed_dense_table_bounds() {
        let dfa = classifier_dfa();
        assert!(dfa.nodes.len() <= MAX_DFA_STATES);
        assert!(non_cacheable_test_timeout_dfa().nodes.len() <= MAX_TEST_TIMEOUT_DFA_STATES);
        assert_eq!(DFA_COLUMNS, 128);
        assert!(
            dfa.nodes
                .iter()
                .all(|node| node.transitions.len() == DFA_COLUMNS)
        );
    }

    #[test]
    fn every_pattern_and_mixed_case_pattern_matches_at_every_chunk_split() {
        for pattern in CLASSIFIER_PATTERNS {
            for bytes in [pattern.as_bytes().to_vec(), alternating_case(pattern)] {
                let expected = oracle_mask(&bytes);
                for split in 0..=bytes.len() {
                    assert_eq!(
                        matcher_mask_with_chunks(&bytes, &[split]),
                        expected,
                        "pattern {pattern:?} split at {split}"
                    );
                }
            }
        }
    }

    #[test]
    fn overlapping_patterns_and_ascii_folding_match_the_reference() {
        for input in [
            &b"x: COMMAND NOT FOUND; command not found"[..],
            &b"prefix TARGET/DEBUG suffix"[..],
            &b"NO SPACE LEFT ON DEVICE and no space left on device"[..],
        ] {
            let expected = oracle_mask(input);
            assert_eq!(matcher_mask_with_chunks(input, &[1, 2, 3, 5]), expected);
        }

        let nested = oracle_mask(b": command not found");
        let colon_command = CLASSIFIER_PATTERNS
            .iter()
            .position(|p| *p == ": command not found")
            .unwrap();
        let command = CLASSIFIER_PATTERNS
            .iter()
            .position(|p| *p == "command not found")
            .unwrap();
        assert_ne!(nested & (1u64 << colon_command), 0);
        assert_ne!(nested & (1u64 << command), 0);
    }

    #[test]
    fn timeout_text_is_tracked_separately_from_classifier_evidence() {
        for pattern in NON_CACHEABLE_TEST_TIMEOUT_PATTERNS {
            for bytes in [pattern.as_bytes().to_vec(), alternating_case(pattern)] {
                for split in 0..=bytes.len() {
                    let mut matcher = PatternMatcher::default();
                    matcher.feed(&bytes[..split]);
                    matcher.feed(&bytes[split..]);
                    assert!(matcher.saw_test_timeout_text(), "pattern {pattern:?}");
                    assert!(
                        matcher.matched_patterns().is_empty(),
                        "timeout text appeared as classifier evidence: {pattern:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn non_ascii_bytes_break_ascii_patterns_without_changing_following_matches() {
        for input in [
            b"permissi\xC3\xB3n denied".as_slice(),
            b"permission denied\xFF",
            b"\xC3permission denied",
        ] {
            assert_eq!(
                matcher_mask_with_chunks(input, &[1, 2, 1, 4]),
                oracle_mask(input)
            );
        }
        assert_eq!(
            matcher_mask_with_chunks(b"permission denied", &[2, 1]),
            oracle_mask(b"permission denied")
        );
    }

    #[test]
    fn deterministic_random_chunking_matches_full_lowered_byte_oracle() {
        let input = b"prefix COMMAND TIMED OUT, then \xC3 bytes, no space left on device; : COMMAND NOT FOUND; target/debug/.fingerprint";
        let expected = oracle_mask(input);
        for seed in 1u64..=256 {
            let mut random = seed;
            let mut offset = 0usize;
            let mut matcher = PatternMatcher::default();
            while offset < input.len() {
                random ^= random << 13;
                random ^= random >> 7;
                random ^= random << 17;
                let width = (random as usize % 19) + 1;
                let end = offset.saturating_add(width).min(input.len());
                matcher.feed(&input[offset..end]);
                offset = end;
            }
            assert_eq!(matcher.matched, expected, "chunk sequence seed {seed}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_capture_caps_header_output_and_footer_together() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("agent.log");
        let file = File::create(&path).unwrap();
        let mut log = BoundedGateLog::from_file(file, AGENT_LOG_MAX_BYTES, "agent").unwrap();
        log.write_header(b"aethyme: agent output capture INCOMPLETE until finalized\n")
            .unwrap();
        log.sync_data().unwrap();
        assert!(
            std::fs::read(&path)
                .unwrap()
                .starts_with(b"aethyme: agent output capture INCOMPLETE")
        );
        let block = [b'x'; 64 * 1024];
        for _ in 0..300 {
            log.record_output(&block);
        }
        log.record_output(b"final agent tail");
        let summary = log.finish();
        log.sync_data().unwrap();
        assert_eq!(summary.output_bytes, 300 * 64 * 1024 + 16);
        assert!(!summary.incomplete);
        let saved = std::fs::read(&path).unwrap();
        assert!(saved.len() <= 16 * 1024 * 1024);
        assert!(saved.windows(16).any(|bytes| bytes == b"final agent tail"));
        let text = String::from_utf8_lossy(&saved);
        assert!(text.contains("agent output capture truncated"));
    }

    #[test]
    fn inherited_capture_refuses_existing_bytes_or_a_nonzero_cursor() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("existing.log");
        std::fs::write(&path, b"preserve").unwrap();
        let file = File::options().write(true).open(&path).unwrap();
        assert!(BoundedGateLog::from_file(file, AGENT_LOG_MAX_BYTES, "agent").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"preserve");
        let mut file = File::create(&path).unwrap();
        file.seek(io::SeekFrom::Start(32 * 1024 * 1024)).unwrap();
        assert!(BoundedGateLog::from_file(file, AGENT_LOG_MAX_BYTES, "agent").is_err());
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
    }

    #[test]
    fn retains_bounded_prefix_tail_and_classifier_evidence() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("gate.log");
        let mut log = BoundedGateLog::create(&path).unwrap();
        log.write_header(b"header\n").unwrap();
        let mut output = vec![b'a'; PREFIX_BUDGET_BYTES + 4096];
        let evidence_at = PREFIX_BUDGET_BYTES + 32;
        let evidence = b"no space left on device";
        output[evidence_at..evidence_at + evidence.len()].copy_from_slice(evidence);
        output.extend(std::iter::repeat_n(b'z', MAX_TAIL_BYTES));
        log.record_output(&output);
        let summary = log.finish();

        assert_eq!(summary.output_bytes, output.len() as u64);
        assert!(!summary.incomplete);
        let saved = std::fs::read(&path).unwrap();
        assert!(saved.len() <= MAX_LOG_BYTES as usize);
        let saved = String::from_utf8_lossy(&saved);
        assert!(saved.starts_with("header\n"));
        assert!(saved.contains("observed "));
        assert!(saved.contains("omitted "));
        assert!(saved.contains("no space left on device"));
        assert!(super::super::is_resource_contention_error(
            "cargo test",
            &path
        ));
        assert!(saved.ends_with(&"z".repeat(MAX_TAIL_BYTES)));
    }

    #[test]
    fn truncated_timeout_text_is_not_written_as_classifier_evidence() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("gate.log");
        let mut log = BoundedGateLog::create(&path).unwrap();
        let mut output = vec![b'a'; PREFIX_BUDGET_BYTES + MAX_TAIL_BYTES + 128];
        let timeout_text = b"Test timed out in 5000ms";
        let timeout_at = PREFIX_BUDGET_BYTES + 64;
        output[timeout_at..timeout_at + timeout_text.len()].copy_from_slice(timeout_text);
        output.extend(std::iter::repeat_n(b'z', MAX_TAIL_BYTES));
        log.record_output(&output);
        log.finish();

        let saved = std::fs::read(&path).unwrap();
        let saved = String::from_utf8_lossy(&saved);
        assert!(saved.contains("test timeout text observed in complete gate stream"));
        assert!(!saved.contains("classifier evidence observed in complete gate stream: timed out"));
        assert!(has_test_timeout_text(&path));
    }

    #[test]
    fn timeout_notes_and_final_capture_notes_keep_the_file_below_the_cap() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("gate.log");
        let mut log = BoundedGateLog::create(&path).unwrap();
        log.write_header(b"header\n").unwrap();
        log.write_note(&vec![b't'; MAX_NOTE_BYTES * 2]);
        log.record_output(&vec![b'o'; PREFIX_BUDGET_BYTES + 1]);
        let summary = log.finish();
        log.append_note_after_finish(&vec![b'n'; FINAL_NOTE_RESERVE_BYTES * 2]);

        assert_eq!(summary.output_bytes, (PREFIX_BUDGET_BYTES + 1) as u64);
        assert!(std::fs::metadata(path).unwrap().len() <= MAX_LOG_BYTES);
    }

    #[cfg(unix)]
    #[test]
    fn stdout_and_stderr_drainers_share_the_bounded_collector() {
        use std::io::Write as _;
        use std::os::unix::net::UnixStream;

        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("gate.log");
        let collector = Arc::new(Mutex::new(BoundedGateLog::create(&path).unwrap()));
        let stop = Arc::new(AtomicBool::new(false));
        let first_output = Arc::new(AtomicI64::new(-1));
        let failed = Arc::new(AtomicBool::new(false));
        let error = Arc::new(Mutex::new(None));
        let started = Instant::now();
        let (stdout_read, mut stdout_write) = UnixStream::pair().unwrap();
        let (stderr_read, mut stderr_write) = UnixStream::pair().unwrap();
        set_nonblocking(&stdout_read).unwrap();
        set_nonblocking(&stderr_read).unwrap();

        std::thread::scope(|scope| {
            let stdout = scope.spawn({
                let collector = collector.clone();
                let stop = stop.clone();
                let first_output = first_output.clone();
                let failed = failed.clone();
                let error = error.clone();
                move || {
                    drain_pipe(
                        stdout_read,
                        collector,
                        stop,
                        first_output,
                        failed,
                        error,
                        started,
                    )
                }
            });
            let stderr = scope.spawn({
                let collector = collector.clone();
                let stop = stop.clone();
                let first_output = first_output.clone();
                let failed = failed.clone();
                let error = error.clone();
                move || {
                    drain_pipe(
                        stderr_read,
                        collector,
                        stop,
                        first_output,
                        failed,
                        error,
                        started,
                    )
                }
            });
            stdout_write.write_all(b"stdout bytes\n").unwrap();
            stderr_write.write_all(b"stderr bytes\n").unwrap();
            drop(stdout_write);
            drop(stderr_write);
            stdout.join().unwrap().unwrap();
            stderr.join().unwrap().unwrap();
        });

        let summary = collector.lock().unwrap().finish();
        let saved = std::fs::read_to_string(path).unwrap();
        assert_eq!(summary.output_bytes, 26);
        assert!(saved.contains("stdout bytes\n"));
        assert!(saved.contains("stderr bytes\n"));
        assert!(first_output.load(Ordering::Acquire) >= 0);
        assert!(!failed.load(Ordering::Acquire));
        assert!(error.lock().unwrap().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn pipe_reader_can_be_cancelled_when_a_descendant_keeps_its_pipe_open() {
        use std::os::unix::net::UnixStream;

        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("gate.log");
        let collector = Arc::new(Mutex::new(BoundedGateLog::create(&path).unwrap()));
        let stop = Arc::new(AtomicBool::new(false));
        let first_output = Arc::new(AtomicI64::new(-1));
        let failed = Arc::new(AtomicBool::new(false));
        let error = Arc::new(Mutex::new(None));
        let (reader, _writer) = UnixStream::pair().unwrap();
        set_nonblocking(&reader).unwrap();
        let handle = std::thread::spawn({
            let collector = collector.clone();
            let stop = stop.clone();
            let first_output = first_output.clone();
            let failed = failed.clone();
            let error = error.clone();
            move || {
                drain_pipe(
                    reader,
                    collector,
                    stop,
                    first_output,
                    failed,
                    error,
                    Instant::now(),
                )
            }
        });
        std::thread::sleep(Duration::from_millis(80));
        assert!(!handle.is_finished(), "the writer keeps the pipe open");
        stop.store(true, Ordering::Release);
        handle.join().unwrap().unwrap();
        assert!(!failed.load(Ordering::Acquire));
    }

    #[test]
    fn classifier_match_can_span_pipe_chunks() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("gate.log");
        let mut log = BoundedGateLog::create(&path).unwrap();
        log.record_output(b"prefix no space left on ");
        log.record_output(b"device suffix");
        let summary = log.finish();
        assert_eq!(summary.output_bytes, 37);
        let saved = std::fs::read_to_string(path).unwrap();
        assert!(saved.contains("no space left on device"));
    }
}
