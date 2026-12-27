//! The command-metrics log trim, and the append protocol it relies on.
//!
//! `.aethyme/logs/command-metrics.jsonl` is append-only, and its retention
//! rule is a pure function of each row's `ts` and the plan's cutoff. A plan
//! records the file's hashes as it saw them, but every broker command appends
//! a row, so those hashes are stale within seconds. Apply therefore re-reads
//! whatever the file holds now and drops only rows older than the reviewed
//! cutoff: rows appended since the plan are newer than the cutoff and are kept
//! byte for byte, as are malformed or timestamp-free lines.
//!
//! Writers take [`open_command_metrics_lock`](crate::file_lock::open_command_metrics_lock)
//! shared around each append; the trim holds it exclusively from its read
//! until after its rename. Once every writer takes the lock, no row can land
//! in the inode being replaced. A writer that does not take it (an older
//! binary, or one that gave up waiting) is narrowed, not excluded: an append
//! seen before the rename restarts the attempt, and the replaced inode is
//! watched for a short settle period after the rename, with anything that
//! lands there copied into the new file. A row such a writer writes after the
//! settle period, through a descriptor it opened before the rename, is still
//! lost. When every attempt sees an append, the trim is skipped. It is
//! housekeeping; losing a row inside retention, or failing a journal over it,
//! would cost more.
//!
//! The checkout retirement worker also applies the policy unattended, at most
//! daily (`Broker::trim_command_metrics_log_if_due`). It uses
//! the same lock, row rule, temporary naming, version checks and post-rename
//! tail copy, but stages first: the expensive pass over the old rows runs
//! without the lock into the trim's temporary, and only the bytes appended
//! since (a tail of seconds) are read, filtered and appended to it under the
//! exclusive lock before the rename. On the busiest repository the log was
//! about 500 MB; reading and filtering that while holding the lock would keep
//! every writer waiting past its 2 s allowance, and each one's unlocked
//! fallback append would restart the attempt until the trim gave up. Staging
//! relies on the log being append-only between trims: the locked phase
//! proceeds only on the same inode, at least as long as what was staged, and
//! any trim replaces the inode.
//!
//! Staging that runs out of its budget keeps its temporary and records where
//! it stopped (broker meta key [`UNATTENDED_TRIM_RESUME_KEY`]): the log's
//! device and inode, the line boundary reached, a fingerprint of the bytes
//! before it, the temporary's length and the row counts so far. The next run
//! continues from there when the log, the fingerprint and the temporary still
//! match the record, and starts over otherwise. Rows staged under an earlier
//! cutoff were judged against that cutoff, which is never later than the
//! current one (a record from a later cutoff is not resumed), so at worst
//! they keep a row the current cutoff would remove.

use super::{
    metric_row_verdict, open_regular_file_nonblocking, retained_metric_bytes_until,
    same_regular_file_version,
};
use crate::file_lock::open_command_metrics_lock;
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod append;
mod append_wait;
mod broker_trim;
mod byte_cap_removal;
mod entry_removal;
mod limits;
mod locks;
mod outcome_types;
mod publish_removal;
mod record;
mod resume_checks;
mod resume_expiry_removal;
mod resume_staged;
mod resume_state;
mod staging;
mod staging_rows;
mod staging_types;
mod stale_removal;
mod temporary_checks;
mod temporary_removal;
mod unattended_limits;
mod unattended_types;

use append::copy_late_tail;
pub(crate) use append::{append_command_metric_line, append_command_metric_line_within};
use append_wait::append_command_metric_line_waiting;
pub(crate) use append_wait::metrics_directories_are_real;
#[cfg(test)]
pub(super) use byte_cap_removal::byte_cap_cutoff;
use byte_cap_removal::record_byte_cap_trim;
pub(super) use byte_cap_removal::{
    COMMAND_METRICS_MAX_BYTES, COMMAND_METRICS_TARGET_BYTES, byte_cap_cutoff_if_over,
};
pub(super) use entry_removal::trim_expired_rows;
#[cfg(test)]
pub(super) use entry_removal::trim_expired_rows_with;
use limits::{APPEND_LOCK_WAIT, LOCK_POLL, TEMPORARY_PREFIX, TEMPORARY_RANDOM_LEN, TRIM_LOCK_WAIT};
pub(super) use limits::{TAIL_SETTLE, TRIM_MAX_ATTEMPTS};
use locks::{lock_exclusive, wait_shared};
pub(super) use outcome_types::{MetricsTrim, TrimPoint};
pub(super) use publish_removal::publish_staged_rows;
use record::record_unattended_trim;
pub(super) use resume_checks::resumable_temporary;
use resume_checks::same_file;
use resume_expiry_removal::expire_resume_if_old;
use resume_staged::resume_staged_temporary;
pub(super) use resume_state::StagingResume;
pub(super) use staging::trim_expired_rows_resuming;
#[cfg(test)]
pub(super) use staging::{stage_retained_rows, trim_expired_rows_unattended};
use staging_rows::stage_retained_rows_checking;
use staging_types::StagingProgress;
pub(super) use staging_types::{StagedLog, Staging};
use stale_removal::{is_temporary_name, remove_stale_temporaries};
use temporary_checks::{
    file_identity, modified_at_least, recorded_temporary_if_valid, source_fingerprint,
};
use temporary_removal::remove_recorded_temporary;
use unattended_limits::{
    RESUME_FINGERPRINT_BYTES, STAGE_BUFFER_BYTES, STAGE_DEADLINE_CHECK_ROWS,
    STALE_TEMPORARY_MIN_AGE, UNATTENDED_TRIM_BUDGET, UNATTENDED_TRIM_INTERVAL_MS,
    UNATTENDED_TRIM_MIN_BUDGET, UNATTENDED_TRIM_RESUME_MS, UNATTENDED_TRIM_RETRY_MS,
};
pub(super) use unattended_limits::{RESUME_SPARE_MAX_AGE_MS, unattended_trim_due};
pub(crate) use unattended_limits::{UNATTENDED_TRIM_NEXT_DUE_KEY, UNATTENDED_TRIM_RESUME_KEY};
pub(super) use unattended_types::{RowCounts, UnattendedTrim};

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = "{\"ts\":1,\"command\":\"old\"}\n";
    const KEPT: &str = "{\"ts\":50,\"command\":\"kept\"}\n";
    const MALFORMED: &str = "not-json\n";
    const LATE: &str = "{\"ts\":60,\"command\":\"late\"}\n";
    const LATER: &str = "{\"ts\":70,\"command\":\"later\"}\n";

    fn log(root: &Path, content: &str) -> std::path::PathBuf {
        let directory = root.join(".aethyme/logs");
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("command-metrics.jsonl");
        std::fs::write(&path, content).unwrap();
        path
    }

    fn append(path: &Path, line: &str) {
        OpenOptions::new()
            .append(true)
            .open(path)
            .unwrap()
            .write_all(line.as_bytes())
            .unwrap();
    }

    /// Three attempts, no settle period, and `at` as the concurrent writer.
    fn trim(root: &Path, path: &Path, at: &mut dyn FnMut(TrimPoint)) -> MetricsTrim {
        let result = trim_expired_rows_with(root, path, 10, 3, Duration::ZERO, None, at);
        result.unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn appends_never_follow_a_symlinked_directory_or_log() {
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("victim.txt");
        std::fs::write(&target, "untouched\n").unwrap();

        // `.aethyme/logs` is a symlink to a directory holding the log name.
        let linked_dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(linked_dir.path().join(".aethyme")).unwrap();
        let elsewhere = outside.path().join("logs");
        std::fs::create_dir(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, linked_dir.path().join(".aethyme/logs")).unwrap();
        let path = linked_dir
            .path()
            .join(".aethyme/logs/command-metrics.jsonl");
        append_command_metric_line(linked_dir.path(), &path, b"x\n");
        assert!(!elsewhere.join("command-metrics.jsonl").exists());

        // The log file itself is a symlink to a file outside the repository.
        let linked_file = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(linked_file.path().join(".aethyme/logs")).unwrap();
        let path = linked_file
            .path()
            .join(".aethyme/logs/command-metrics.jsonl");
        std::os::unix::fs::symlink(&target, &path).unwrap();
        append_command_metric_line(linked_file.path(), &path, b"x\n");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "untouched\n");

        // `.aethyme` itself is a symlink.
        let linked_root = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), linked_root.path().join(".aethyme")).unwrap();
        assert!(!metrics_directories_are_real(linked_root.path()));
    }

    #[test]
    fn trim_drops_only_expired_rows_and_keeps_malformed_lines_in_order() {
        let root = tempfile::tempdir().unwrap();
        let path = log(root.path(), &format!("{OLD}{MALFORMED}{KEPT}"));

        let outcome = trim(root.path(), &path, &mut |_| {});

        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{MALFORMED}{KEPT}")
        );
        assert!(matches!(
            outcome,
            MetricsTrim::Trimmed {
                attempts: 1,
                recovered_tail_bytes: 0,
                ..
            }
        ));
        assert_eq!(
            trim(root.path(), &path, &mut |_| {}),
            MetricsTrim::NothingExpired {
                attempts: 1,
                stale_temporaries_removed: 0,
            }
        );
    }

    #[test]
    fn an_unlocked_append_before_the_rename_restarts_the_attempt_and_is_kept() {
        let root = tempfile::tempdir().unwrap();
        let path = log(root.path(), &format!("{OLD}{KEPT}"));
        let writer_path = path.clone();

        let outcome = trim(root.path(), &path, &mut |point| {
            if point == (TrimPoint::BeforePublish { attempt: 1 }) {
                append(&writer_path, LATE);
            }
        });

        assert!(
            matches!(outcome, MetricsTrim::Trimmed { attempts: 2, .. }),
            "{outcome:?}"
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{KEPT}{LATE}")
        );
    }

    #[test]
    fn an_append_to_the_replaced_inode_after_the_rename_is_copied_forward() {
        let root = tempfile::tempdir().unwrap();
        let path = log(root.path(), &format!("{OLD}{KEPT}"));
        let writer_path = path.clone();
        // A writer that opened the log before the rename and writes after it.
        let mut early_writer: Option<File> = None;

        let outcome = trim(root.path(), &path, &mut |point| match point {
            TrimPoint::BeforePublish { .. } => {
                early_writer = Some(OpenOptions::new().append(true).open(&writer_path).unwrap());
            }
            TrimPoint::AfterPublish { .. } => {
                early_writer
                    .as_mut()
                    .unwrap()
                    .write_all(LATE.as_bytes())
                    .unwrap();
            }
        });

        assert_eq!(
            outcome,
            MetricsTrim::Trimmed {
                bytes_before: (OLD.len() + KEPT.len()) as u64,
                bytes_after: (KEPT.len() + LATE.len()) as u64,
                attempts: 1,
                recovered_tail_bytes: LATE.len() as u64,
                stale_temporaries_removed: 0,
            }
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{KEPT}{LATE}")
        );
    }

    #[test]
    fn a_partial_late_row_is_copied_whole_lines_first_and_never_dropped() {
        let root = tempfile::tempdir().unwrap();
        let path = log(root.path(), &format!("{OLD}{KEPT}"));
        let writer_path = path.clone();
        let mut early_writer: Option<File> = None;
        let mut at = |point: TrimPoint| match point {
            TrimPoint::BeforePublish { .. } => {
                early_writer = Some(OpenOptions::new().append(true).open(&writer_path).unwrap());
            }
            TrimPoint::AfterPublish { .. } => {
                let late = format!("{LATE}{{\"ts\":61");
                let writer = early_writer.as_mut().unwrap();
                writer.write_all(late.as_bytes()).unwrap();
            }
        };

        // Whatever the runner's timing, the settle period copies the whole
        // row first and the unterminated bytes when it ends.
        let settle = Duration::from_millis(30);
        let result = trim_expired_rows_with(root.path(), &path, 10, 3, settle, None, &mut at);
        let outcome = result.unwrap();

        assert!(
            matches!(outcome, MetricsTrim::Trimmed { attempts: 1, .. }),
            "{outcome:?}"
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{KEPT}{LATE}{{\"ts\":61")
        );
    }

    #[test]
    fn a_log_that_grows_on_every_attempt_is_skipped_without_losing_a_row() {
        let root = tempfile::tempdir().unwrap();
        let path = log(root.path(), &format!("{OLD}{KEPT}"));
        let writer_path = path.clone();

        let outcome = trim(root.path(), &path, &mut |point| {
            if matches!(point, TrimPoint::BeforePublish { .. }) {
                append(&writer_path, LATE);
            }
        });

        assert_eq!(
            outcome,
            MetricsTrim::SkippedConcurrentAppend { attempts: 3 }
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{OLD}{KEPT}{LATE}{LATE}{LATE}"),
            "a skipped trim removes nothing and keeps every appended row"
        );
    }

    #[test]
    fn writers_take_the_append_lock_the_trim_holds_exclusively() {
        let root = tempfile::tempdir().unwrap();
        let path = log(root.path(), &format!("{OLD}{KEPT}"));
        let repo = root.path().to_path_buf();
        let log_path = path.clone();
        let mut locked_during_trim = None;

        let outcome = trim(root.path(), &path, &mut |point| {
            if point == (TrimPoint::BeforePublish { attempt: 1 }) {
                let (line, wait) = (LATE.as_bytes(), Duration::ZERO);
                let locked = append_command_metric_line_waiting(&repo, &log_path, line, wait);
                locked_during_trim = Some(locked);
            }
        });

        assert_eq!(
            locked_during_trim,
            Some(false),
            "the trim holds the append lock exclusively"
        );
        assert!(
            append_command_metric_line(root.path(), &path, LATER.as_bytes()),
            "a writer takes the append lock once the trim releases it"
        );
        // The unlocked fallback row restarted the attempt and was kept.
        assert!(
            matches!(outcome, MetricsTrim::Trimmed { attempts: 2, .. }),
            "{outcome:?}"
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{KEPT}{LATE}{LATER}")
        );
    }

    #[test]
    fn a_locked_writer_waits_for_the_trim_and_lands_in_the_new_file() {
        let root = tempfile::tempdir().unwrap();
        let path = log(root.path(), &format!("{OLD}{KEPT}"));
        let main_root = root.path().to_path_buf();
        let writer_path = path.clone();
        let mut writer: Option<std::thread::JoinHandle<bool>> = None;

        let outcome = trim(root.path(), &path, &mut |point| {
            if point == (TrimPoint::BeforePublish { attempt: 1 }) {
                let (main_root, writer_path) = (main_root.clone(), writer_path.clone());
                let (started, wait) = std::sync::mpsc::channel();
                writer = Some(std::thread::spawn(move || {
                    started.send(()).unwrap();
                    append_command_metric_line(&main_root, &writer_path, LATE.as_bytes())
                }));
                wait.recv().unwrap();
            }
        });
        writer.unwrap().join().unwrap();

        // However the runner schedules the writer, its row survives: blocked
        // on the lock it appends to the new file, and any unlocked fallback
        // is caught by the version checks or the post-rename copy.
        assert!(
            matches!(outcome, MetricsTrim::Trimmed { .. }),
            "{outcome:?}"
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{KEPT}{LATE}")
        );
    }

    #[test]
    fn only_the_trims_own_stale_temporaries_are_removed() {
        let root = tempfile::tempdir().unwrap();
        let path = log(root.path(), KEPT);
        let directory = path.parent().unwrap();
        let stale = directory.join(".command-metrics.jsonl-a1B2c3");
        let kept = [
            directory.join(".command-metrics.jsonl-a1B2c"),
            directory.join(".command-metrics.jsonl-a1B2c3.tmp"),
            directory.join(".command-metrics.jsonl-a1-2c3"),
            directory.join("command-metrics.jsonl-a1B2c3"),
        ];
        for file in std::iter::once(&stale).chain(&kept) {
            std::fs::write(file, "partial").unwrap();
            age(file);
        }
        let stale_directory = directory.join(".command-metrics.jsonl-d1r2c3");
        std::fs::create_dir(&stale_directory).unwrap();

        assert_eq!(
            trim(root.path(), &path, &mut |_| {}),
            MetricsTrim::NothingExpired {
                attempts: 1,
                stale_temporaries_removed: 1,
            }
        );
        assert!(!stale.exists());
        assert!(kept.iter().all(|file| file.exists()));
        assert!(stale_directory.is_dir(), "only regular files are removed");
    }

    #[test]
    fn an_unavailable_append_lock_trims_nothing() {
        let root = tempfile::tempdir().unwrap();
        let path = log(root.path(), &format!("{OLD}{KEPT}"));
        let run = root.path().join(".aethyme/run");
        std::fs::write(&run, "not a directory").unwrap();

        assert!(matches!(
            trim(root.path(), &path, &mut |_| {}),
            MetricsTrim::LockUnavailable(_)
        ));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{OLD}{KEPT}")
        );
    }

    #[test]
    fn a_missing_log_or_a_symlink_is_never_replaced() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(".aethyme/logs/command-metrics.jsonl");
        assert_eq!(trim(root.path(), &path, &mut |_| {}), MetricsTrim::Missing);
        #[cfg(unix)]
        {
            let target = root.path().join("elsewhere.jsonl");
            std::fs::write(&target, OLD).unwrap();
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(&target, &path).unwrap();
            assert!(matches!(
                trim(root.path(), &path, &mut |_| {}),
                MetricsTrim::Refused(_)
            ));
            assert_eq!(std::fs::read_to_string(&target).unwrap(), OLD);
        }
    }

    /// Make `file` look last written an hour ago.
    fn age(file: &Path) {
        let hour_ago = std::time::SystemTime::now() - Duration::from_secs(3_600);
        let handle = OpenOptions::new().write(true).open(file).unwrap();
        handle.set_modified(hour_ago).unwrap();
    }

    #[cfg(unix)]
    fn far_deadline() -> Instant {
        Instant::now() + Duration::from_secs(600)
    }

    /// Stage, run `between` as a writer, then publish with no settle period.
    #[cfg(unix)]
    fn unattended(
        root: &Path,
        path: &Path,
        between: &mut dyn FnMut(),
        at: &mut dyn FnMut(TrimPoint),
    ) -> UnattendedTrim {
        match stage_retained_rows(path, 10, far_deadline()).unwrap() {
            Ok(staged) => {
                between();
                publish_staged_rows(root, path, 10, staged, 3, Duration::ZERO, at).unwrap()
            }
            Err(done) => done,
        }
    }

    #[cfg(unix)]
    fn trimmed_rows(outcome: &UnattendedTrim) -> RowCounts {
        match outcome {
            UnattendedTrim::Finished {
                outcome: MetricsTrim::Trimmed { .. },
                rows,
            } => *rows,
            other => panic!("expected a trim, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn unattended_trim_drops_expired_rows_and_keeps_newer_and_malformed_in_order() {
        let root = tempfile::tempdir().unwrap();
        let path = log(root.path(), &format!("{OLD}{MALFORMED}{OLD}{KEPT}"));

        let outcome = trim_expired_rows_unattended(root.path(), &path, 10, far_deadline());
        let outcome = outcome.unwrap();

        assert_eq!(
            trimmed_rows(&outcome),
            RowCounts {
                removed: 2,
                kept: 2
            }
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{MALFORMED}{KEPT}")
        );
        let directory = path.parent().unwrap();
        let leftovers = std::fs::read_dir(directory).unwrap().count();
        assert_eq!(leftovers, 1, "the staged temporary became the log");
    }

    #[cfg(unix)]
    #[test]
    fn unattended_trim_within_policy_leaves_the_log_untouched() {
        let root = tempfile::tempdir().unwrap();
        let path = log(root.path(), &format!("{KEPT}{MALFORMED}{LATE}"));
        #[cfg(unix)]
        let inode = {
            use std::os::unix::fs::MetadataExt;
            std::fs::metadata(&path).unwrap().ino()
        };

        let outcome = trim_expired_rows_unattended(root.path(), &path, 10, far_deadline());

        assert_eq!(
            outcome.unwrap(),
            UnattendedTrim::Finished {
                outcome: MetricsTrim::NothingExpired {
                    attempts: 1,
                    stale_temporaries_removed: 0,
                },
                rows: RowCounts {
                    removed: 0,
                    kept: 3
                },
            }
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{KEPT}{MALFORMED}{LATE}")
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert_eq!(std::fs::metadata(&path).unwrap().ino(), inode);
        }
        let entries = std::fs::read_dir(path.parent().unwrap()).unwrap().count();
        assert_eq!(entries, 1, "no temporary is left behind");
    }

    #[cfg(unix)]
    #[test]
    fn rows_appended_while_staging_are_filtered_under_the_lock_and_kept() {
        let root = tempfile::tempdir().unwrap();
        // A writer is mid-row when staging reads: the unterminated line is
        // left to the locked phase.
        let path = log(root.path(), &format!("{OLD}{KEPT}{{\"ts\":60,"));
        let writer_path = path.clone();

        let outcome = unattended(
            root.path(),
            &path,
            &mut || {
                append(&writer_path, "\"command\":\"late\"}\n");
                append(&writer_path, OLD);
                append(&writer_path, LATER);
            },
            &mut |_| {},
        );

        assert_eq!(
            trimmed_rows(&outcome),
            RowCounts {
                removed: 2,
                kept: 3
            }
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{KEPT}{{\"ts\":60,\"command\":\"late\"}}\n{LATER}")
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_unterminated_last_line_is_kept_as_the_reviewed_trim_keeps_it() {
        let root = tempfile::tempdir().unwrap();
        let path = log(root.path(), &format!("{OLD}{KEPT}{{\"ts\":61"));

        let outcome = trim_expired_rows_unattended(root.path(), &path, 10, far_deadline());

        assert!(matches!(
            outcome.unwrap(),
            UnattendedTrim::Finished {
                outcome: MetricsTrim::Trimmed { .. },
                ..
            }
        ));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{KEPT}{{\"ts\":61")
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_unattended_unlocked_append_before_the_rename_restarts_and_is_kept() {
        let root = tempfile::tempdir().unwrap();
        let path = log(root.path(), &format!("{OLD}{KEPT}"));
        let writer_path = path.clone();

        let outcome = unattended(root.path(), &path, &mut || {}, &mut |point| {
            if point == (TrimPoint::BeforePublish { attempt: 1 }) {
                append(&writer_path, LATE);
            }
        });

        assert!(
            matches!(
                outcome,
                UnattendedTrim::Finished {
                    outcome: MetricsTrim::Trimmed { attempts: 2, .. },
                    ..
                }
            ),
            "{outcome:?}"
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{KEPT}{LATE}"),
            "the first attempt's tail is not duplicated by the second"
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_unattended_append_to_the_replaced_inode_is_copied_forward() {
        let root = tempfile::tempdir().unwrap();
        let path = log(root.path(), &format!("{OLD}{KEPT}"));
        let writer_path = path.clone();
        let mut early_writer: Option<File> = None;

        let outcome = unattended(root.path(), &path, &mut || {}, &mut |point| match point {
            TrimPoint::BeforePublish { .. } => {
                early_writer = Some(OpenOptions::new().append(true).open(&writer_path).unwrap());
            }
            TrimPoint::AfterPublish { .. } => {
                let writer = early_writer.as_mut().unwrap();
                writer.write_all(LATE.as_bytes()).unwrap();
            }
        });

        assert!(
            matches!(
                outcome,
                UnattendedTrim::Finished {
                    outcome: MetricsTrim::Trimmed {
                        recovered_tail_bytes,
                        ..
                    },
                    ..
                } if recovered_tail_bytes == LATE.len() as u64
            ),
            "{outcome:?}"
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{KEPT}{LATE}")
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_log_replaced_since_staging_is_not_published_over() {
        let root = tempfile::tempdir().unwrap();
        let path = log(root.path(), &format!("{OLD}{OLD}{KEPT}"));
        let replaced = format!("{KEPT}{LATE}{LATER}");
        let writer_path = path.clone();

        // Another trim (a reviewed `gc apply`) replaced the log meanwhile,
        // with a file at least as long as what was staged.
        let outcome = unattended(
            root.path(),
            &path,
            &mut || {
                let other = writer_path.with_file_name("other");
                std::fs::write(&other, &replaced).unwrap();
                std::fs::rename(&other, &writer_path).unwrap();
            },
            &mut |_| {},
        );

        assert!(
            matches!(
                outcome,
                UnattendedTrim::Finished {
                    outcome: MetricsTrim::SkippedConcurrentAppend { attempts: 1 },
                    rows: RowCounts {
                        removed: 2,
                        kept: 1
                    },
                }
            ),
            "{outcome:?}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), replaced);
        let entries = std::fs::read_dir(path.parent().unwrap()).unwrap().count();
        assert_eq!(entries, 1, "the abandoned staging is removed");
    }

    #[cfg(unix)]
    #[test]
    fn an_exhausted_staging_budget_changes_nothing() {
        let root = tempfile::tempdir().unwrap();
        let path = log(root.path(), &format!("{OLD}{KEPT}"));

        let outcome = trim_expired_rows_unattended(root.path(), &path, 10, Instant::now());

        assert_eq!(
            outcome.unwrap(),
            UnattendedTrim::BudgetExhausted {
                bytes_scanned: 0,
                resume: None,
            }
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{OLD}{KEPT}")
        );
        let entries = std::fs::read_dir(path.parent().unwrap()).unwrap().count();
        assert_eq!(entries, 1, "no temporary is left behind");
    }

    #[cfg(unix)]
    #[test]
    fn a_missing_log_is_a_finished_unattended_trim() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(".aethyme/logs/command-metrics.jsonl");
        let outcome = trim_expired_rows_unattended(root.path(), &path, 10, far_deadline());
        let outcome = outcome.unwrap();
        assert_eq!(
            outcome,
            UnattendedTrim::Finished {
                outcome: MetricsTrim::Missing,
                rows: RowCounts::default(),
            }
        );
        assert_eq!(outcome.next_due_in_ms(), UNATTENDED_TRIM_INTERVAL_MS);
    }

    #[test]
    fn the_unattended_trim_runs_at_most_on_its_interval() {
        let now = 100 * UNATTENDED_TRIM_INTERVAL_MS;
        assert!(unattended_trim_due(None, now), "never run");
        assert!(unattended_trim_due(Some(now), now), "due now");
        assert!(unattended_trim_due(Some(now - 1), now), "overdue");
        assert!(!unattended_trim_due(Some(now + 1), now), "not yet due");
        assert!(
            !unattended_trim_due(Some(now + UNATTENDED_TRIM_INTERVAL_MS), now),
            "a day ahead is the interval, not a clock that went back"
        );
        assert!(
            unattended_trim_due(Some(now + UNATTENDED_TRIM_INTERVAL_MS + 1), now),
            "a clock that went back runs it"
        );

        let finished = |outcome| UnattendedTrim::Finished {
            outcome,
            rows: RowCounts::default(),
        };
        let nothing = finished(MetricsTrim::NothingExpired {
            attempts: 1,
            stale_temporaries_removed: 0,
        });
        assert_eq!(nothing.next_due_in_ms(), UNATTENDED_TRIM_INTERVAL_MS);
        let skipped = finished(MetricsTrim::SkippedConcurrentAppend { attempts: 3 });
        assert_eq!(skipped.next_due_in_ms(), UNATTENDED_TRIM_RETRY_MS);
        let exhausted = UnattendedTrim::BudgetExhausted {
            bytes_scanned: 0,
            resume: None,
        };
        assert_eq!(exhausted.next_due_in_ms(), UNATTENDED_TRIM_RETRY_MS);
        let resumable = UnattendedTrim::BudgetExhausted {
            bytes_scanned: 1,
            resume: Some(Box::new(StagingResume {
                device: 1,
                inode: 2,
                fingerprint: String::new(),
                source_offset: 1,
                staged_bytes: 0,
                removed: 1,
                kept: 0,
                newest: None,
                cutoff: 10,
                temporary: ".command-metrics.jsonl-a1B2c3".into(),
                recorded_at_ms: 0,
            })),
        };
        assert_eq!(
            resumable.next_due_in_ms(),
            UNATTENDED_TRIM_RESUME_MS,
            "kept progress is resumed on the next run"
        );
    }

    #[test]
    fn a_trim_keeps_its_own_staged_temporary_but_removes_stale_ones() {
        let root = tempfile::tempdir().unwrap();
        let path = log(root.path(), KEPT);
        let directory = path.parent().unwrap();
        let own = directory.join(".command-metrics.jsonl-Own123");
        let stale = directory.join(".command-metrics.jsonl-Old456");
        let young = directory.join(".command-metrics.jsonl-New789");
        std::fs::write(&own, "staged").unwrap();
        std::fs::write(&stale, "partial").unwrap();
        std::fs::write(&young, "staging").unwrap();
        age(&own);
        age(&stale);

        assert_eq!(remove_stale_temporaries(&path, Some(own.as_path())), 1);
        assert!(own.exists());
        assert!(!stale.exists());
        assert!(
            young.exists(),
            "a recently written temporary may be another trim's staging"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_log_whose_newest_row_is_older_than_the_cutoff_is_not_trimmed() {
        let root = tempfile::tempdir().unwrap();
        let path = log(root.path(), &format!("{OLD}{MALFORMED}{OLD}"));

        let outcome = trim_expired_rows_unattended(root.path(), &path, 10, far_deadline());

        assert_eq!(
            outcome.unwrap(),
            UnattendedTrim::ClockSuspect {
                cutoff: 10,
                newest_row_ts: 1,
                rows: RowCounts {
                    removed: 2,
                    kept: 1
                },
            }
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{OLD}{MALFORMED}{OLD}")
        );
        let entries = std::fs::read_dir(path.parent().unwrap()).unwrap().count();
        assert_eq!(entries, 1, "no temporary is left behind");
    }

    /// Stage from `resume` under `cutoff`, running out of budget once
    /// `budget_rows` rows were read in this attempt (never with `None`).
    #[cfg(unix)]
    fn stage_rows(
        path: &Path,
        cutoff: i64,
        resume: Option<&StagingResume>,
        budget_rows: Option<u64>,
    ) -> Staging {
        let mut checks = 0_u64;
        stage_retained_rows_checking(path, cutoff, resume, 1, &mut || {
            let out = budget_rows.is_some_and(|rows| checks >= rows);
            checks += 1;
            out
        })
        .unwrap()
    }

    /// The resume record of a staging that ran out of budget.
    #[cfg(unix)]
    fn exhausted(staging: Staging) -> StagingResume {
        match staging.result {
            Err(UnattendedTrim::BudgetExhausted {
                bytes_scanned,
                resume: Some(resume),
            }) => {
                assert_eq!(bytes_scanned, resume.source_offset);
                *resume
            }
            Err(other) => panic!("expected an exhausted budget, got {other:?}"),
            Ok(_) => panic!("expected an exhausted budget, got a staged log"),
        }
    }

    /// Publish a staging that finished, with no settle period.
    #[cfg(unix)]
    fn publish(root: &Path, path: &Path, staging: Staging) -> UnattendedTrim {
        match staging.result {
            Ok(staged) => {
                publish_staged_rows(root, path, 10, staged, 3, Duration::ZERO, &mut |_| {}).unwrap()
            }
            Err(done) => panic!("expected a staged log, got {done:?}"),
        }
    }

    /// What a one-shot unattended trim leaves of `content`.
    #[cfg(unix)]
    fn one_shot(content: &str) -> (String, RowCounts) {
        let root = tempfile::tempdir().unwrap();
        let path = log(root.path(), content);
        let outcome = trim_expired_rows_unattended(root.path(), &path, 10, far_deadline());
        let rows = trimmed_rows(&outcome.unwrap());
        (std::fs::read_to_string(&path).unwrap(), rows)
    }

    #[cfg(unix)]
    fn temporaries(path: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| is_temporary_name(name))
            .collect();
        names.sort();
        names
    }

    #[cfg(unix)]
    #[test]
    fn exhausted_staging_resumes_and_publishes_what_a_one_shot_trim_would() {
        let root = tempfile::tempdir().unwrap();
        let first = format!("{OLD}{KEPT}{OLD}{MALFORMED}");
        let path = log(root.path(), &first);

        let resume = exhausted(stage_rows(&path, 10, None, Some(2)));
        assert_eq!(resume.source_offset, (OLD.len() + KEPT.len()) as u64);
        assert_eq!(resume.staged_bytes, KEPT.len() as u64);
        assert_eq!((resume.removed, resume.kept), (1, 1));
        assert_eq!(resume.newest, Some(50));
        assert_eq!(temporaries(&path), vec![resume.temporary.clone()]);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), first, "unchanged");

        // Writers append between attempts; the next attempt continues.
        append(&path, OLD);
        append(&path, LATE);
        let second = stage_rows(&path, 10, Some(&resume), Some(2));
        assert_eq!(second.resumed_from_bytes, resume.source_offset);
        let resume_again = exhausted(second);
        assert_eq!(resume_again.temporary, resume.temporary);
        assert_eq!(
            resume_again.source_offset,
            resume.source_offset + (OLD.len() + MALFORMED.len()) as u64
        );

        // A later cutoff resumes rows staged under an earlier one.
        append(&path, LATER);
        let last = stage_rows(&path, 11, Some(&resume_again), None);
        assert_eq!(last.resumed_from_bytes, resume_again.source_offset);
        let outcome = publish(root.path(), &path, last);

        let content = format!("{first}{OLD}{LATE}{LATER}");
        let (expected, rows) = one_shot(&content);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
        assert_eq!(trimmed_rows(&outcome), rows);
        assert!(
            temporaries(&path).is_empty(),
            "the temporary became the log"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_log_replaced_or_rewritten_between_attempts_restarts_staging() {
        for rewrite_in_place in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let path = log(root.path(), &format!("{OLD}{KEPT}{OLD}"));
            let resume = exhausted(stage_rows(&path, 10, None, Some(2)));
            // Same length and longer, so only the identity or the
            // fingerprint tells the logs apart.
            let replaced = format!("{KEPT}{OLD}{OLD}{LATE}");
            if rewrite_in_place {
                std::fs::write(&path, &replaced).unwrap();
            } else {
                let other = path.with_file_name("other");
                std::fs::write(&other, &replaced).unwrap();
                std::fs::rename(&other, &path).unwrap();
            }

            let staging = stage_rows(&path, 10, Some(&resume), None);

            assert_eq!(
                staging.resumed_from_bytes, 0,
                "in place: {rewrite_in_place}"
            );
            assert!(
                !path.with_file_name(&resume.temporary).exists(),
                "the recorded temporary is removed"
            );
            let outcome = publish(root.path(), &path, staging);
            let (expected, rows) = one_shot(&replaced);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
            assert_eq!(trimmed_rows(&outcome), rows);
            assert!(temporaries(&path).is_empty());
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_truncated_or_missing_temporary_or_an_earlier_cutoff_restarts_staging() {
        enum Damage {
            Truncated,
            Extended,
            Missing,
            EarlierCutoff,
        }
        for damage in [
            Damage::Truncated,
            Damage::Extended,
            Damage::Missing,
            Damage::EarlierCutoff,
        ] {
            let root = tempfile::tempdir().unwrap();
            let content = format!("{OLD}{KEPT}{OLD}{LATE}");
            let path = log(root.path(), &content);
            let resume = exhausted(stage_rows(&path, 10, None, Some(2)));
            let temporary = path.with_file_name(&resume.temporary);
            let mut cutoff = 10;
            match damage {
                Damage::Truncated => {
                    let file = OpenOptions::new().write(true).open(&temporary).unwrap();
                    file.set_len(resume.staged_bytes - 1).unwrap();
                }
                Damage::Extended => append(&temporary, LATE),
                Damage::Missing => std::fs::remove_file(&temporary).unwrap(),
                Damage::EarlierCutoff => cutoff = 9,
            }

            let staging = stage_rows(&path, cutoff, Some(&resume), None);

            assert_eq!(staging.resumed_from_bytes, 0);
            assert!(!temporary.exists(), "the recorded temporary is removed");
            let outcome = match staging.result {
                Ok(staged) => publish_staged_rows(
                    root.path(),
                    &path,
                    cutoff,
                    staged,
                    3,
                    Duration::ZERO,
                    &mut |_| {},
                )
                .unwrap(),
                Err(done) => panic!("expected a staged log, got {done:?}"),
            };
            let (expected, rows) = one_shot(&content);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
            assert_eq!(trimmed_rows(&outcome), rows);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_resume_that_finishes_without_publishing_removes_its_temporary() {
        let root = tempfile::tempdir().unwrap();
        let path = log(root.path(), &format!("{OLD}{OLD}{MALFORMED}"));
        let resume = exhausted(stage_rows(&path, 10, None, Some(1)));

        // Every timestamped row is expired: the clock check keeps the log.
        let staging = stage_rows(&path, 10, Some(&resume), None);

        assert_eq!(staging.resumed_from_bytes, resume.source_offset);
        assert!(matches!(
            staging.result,
            Err(UnattendedTrim::ClockSuspect {
                newest_row_ts: 1,
                rows: RowCounts {
                    removed: 2,
                    kept: 1
                },
                ..
            })
        ));
        assert!(temporaries(&path).is_empty());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{OLD}{OLD}{MALFORMED}")
        );
    }

    #[cfg(unix)]
    #[test]
    fn stale_temporary_sweeps_spare_a_resumable_temporary_while_its_record_matches() {
        let root = tempfile::tempdir().unwrap();
        let path = log(root.path(), &format!("{OLD}{KEPT}{OLD}{MALFORMED}"));
        let resume = exhausted(stage_rows(&path, 10, None, Some(2)));
        let temporary = path.with_file_name(&resume.temporary);
        let stale = path.with_file_name(".command-metrics.jsonl-Old456");
        std::fs::write(&stale, "partial").unwrap();
        age(&temporary);
        age(&stale);

        let spare = recorded_temporary_if_valid(&resume, &path);
        assert_eq!(spare.as_deref(), Some(temporary.as_path()));
        // A reviewed trim's sweep keeps it and removes the stale one.
        let outcome = trim_expired_rows_with(
            root.path(),
            &path,
            10,
            3,
            Duration::ZERO,
            spare.as_deref(),
            &mut |_| {},
        )
        .unwrap();
        assert!(
            matches!(
                outcome,
                MetricsTrim::Trimmed {
                    stale_temporaries_removed: 1,
                    ..
                }
            ),
            "{outcome:?}"
        );
        assert!(temporary.exists());
        assert!(!stale.exists());

        // That trim replaced the log, so the record no longer matches: the
        // temporary is no longer spared, and the next unattended attempt
        // starts over and removes it.
        assert_eq!(recorded_temporary_if_valid(&resume, &path), None);
        let staging = stage_rows(&path, 10, Some(&resume), None);
        assert_eq!(staging.resumed_from_bytes, 0);
        assert!(!temporary.exists());
        assert!(temporaries(&path).is_empty());
    }

    /// A resume record spares its temporary for a day after it was written;
    /// past that (or with no time recorded) the record is cleared, only if
    /// unchanged, and the temporary removed, so a temporary is never spared
    /// indefinitely once unattended trims stop.
    #[cfg(unix)]
    #[test]
    fn a_resume_record_spares_its_temporary_for_a_day_only() {
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().canonicalize().unwrap();
        git_repository(&root);
        let storage = crate::test_storage::TestStorage::new();
        let broker = storage.open(&root).unwrap();
        let path = log(broker.main_root(), &format!("{OLD}{KEPT}{OLD}{MALFORMED}"));
        let mut resume = exhausted(stage_rows(&path, 10, None, Some(2)));
        let temporary = path.with_file_name(&resume.temporary);
        let now = crate::clock::epoch_ms();
        assert!(now - resume.recorded_at_ms < 60_000, "dated when written");

        // Pure expiry: a day after it was written, a legacy record without a
        // time, but not a record dated ahead of the clock.
        assert!(!resume.expired(resume.recorded_at_ms + RESUME_SPARE_MAX_AGE_MS - 1));
        assert!(resume.expired(resume.recorded_at_ms + RESUME_SPARE_MAX_AGE_MS));
        assert!(!resume.expired(resume.recorded_at_ms - 1));
        let legacy = StagingResume::parse(
            &serde_json::to_string(&serde_json::json!({
                "device": 1, "inode": 2, "fingerprint": "", "source_offset": 1,
                "staged_bytes": 0, "removed": 0, "kept": 0, "newest": null,
                "cutoff": 10, "temporary": ".command-metrics.jsonl-L3gacy",
            }))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(legacy.recorded_at_ms, 0);
        assert!(legacy.expired(now));

        // Fresh: spared, nothing removed.
        broker
            .store_ref()
            .meta_set(UNATTENDED_TRIM_RESUME_KEY, &resume.to_json())
            .unwrap();
        assert_eq!(
            resumable_temporary(broker.store_ref(), &path).as_deref(),
            Some(temporary.as_path())
        );
        assert!(temporary.exists());

        // A day old but its temporary just written: not spared, the record
        // cleared, but the temporary stays for the stale-temporary sweep
        // (a trim may be staging into it).
        resume.recorded_at_ms = now - RESUME_SPARE_MAX_AGE_MS - 1;
        broker
            .store_ref()
            .meta_set(UNATTENDED_TRIM_RESUME_KEY, &resume.to_json())
            .unwrap();
        assert_eq!(resumable_temporary(broker.store_ref(), &path), None);
        assert!(temporary.exists(), "a recently modified temporary stays");

        // A day old and quiet for the guard: the temporary removed, the
        // record cleared.
        std::fs::File::options()
            .write(true)
            .open(&temporary)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - STALE_TEMPORARY_MIN_AGE)
            .unwrap();
        broker
            .store_ref()
            .meta_set(UNATTENDED_TRIM_RESUME_KEY, &resume.to_json())
            .unwrap();
        assert_eq!(resumable_temporary(broker.store_ref(), &path), None);
        assert!(!temporary.exists(), "the expired temporary is removed");
        assert_eq!(
            broker
                .store_ref()
                .meta_get(UNATTENDED_TRIM_RESUME_KEY)
                .unwrap()
                .as_deref(),
            Some("")
        );
    }

    #[cfg(not(unix))]
    #[test]
    fn the_unattended_trim_does_not_run_without_inode_numbers() {
        let root = tempfile::tempdir().unwrap();
        let path = log(root.path(), &format!("{OLD}{KEPT}"));
        let deadline = Instant::now() + Duration::from_secs(600);

        let outcome = trim_expired_rows_unattended(root.path(), &path, 10, deadline).unwrap();

        assert_eq!(outcome, UnattendedTrim::Unsupported);
        assert_eq!(outcome.next_due_in_ms(), UNATTENDED_TRIM_INTERVAL_MS);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{OLD}{KEPT}")
        );
    }

    #[cfg(unix)]
    fn git_repository(root: &Path) {
        let git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .args([
                    "-c",
                    "user.name=Trim test",
                    "-c",
                    "user.email=trim@example.invalid",
                ])
                .args(args)
                .current_dir(root)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(&["add", "README.md"]);
        git(&["commit", "-qm", "fixture"]);
    }

    #[cfg(unix)]
    #[test]
    fn the_broker_trims_to_command_metrics_days_and_schedules_the_next_trim() {
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().canonicalize().unwrap();
        git_repository(&root);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\ncommand_metrics_days = 7\n",
        )
        .unwrap();
        let storage = crate::test_storage::TestStorage::new();
        let broker = storage.open(&root).unwrap();
        let main_root = broker.main_root().to_path_buf();
        let path = main_root.join(crate::retention::COMMAND_METRICS_LOG);
        let before_ms = crate::clock::epoch_ms();
        let cutoff = super::super::cutoff(super::super::utc_day_floor_ms(before_ms), 7);
        let row = |ts: i64, command: &str| format!("{{\"ts\":{ts},\"command\":\"{command}\"}}\n");
        let outside = row(cutoff - 1, "outside");
        let inside = row(cutoff, "inside");
        let fresh = row(before_ms, "fresh");
        let content = format!("{outside}{inside}{fresh}");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &content).unwrap();
        let next_due = |broker: &crate::Broker| -> Option<i64> {
            broker
                .store_ref()
                .meta_get(UNATTENDED_TRIM_NEXT_DUE_KEY)
                .unwrap()
                .map(|value| value.parse().unwrap())
        };
        let deadline = || Instant::now() + Duration::from_secs(120);

        // A read-only store neither trims nor schedules.
        let connection = broker.store_ref().connection();
        connection.pragma_update(None, "query_only", true).unwrap();
        assert!(broker.store_ref().is_read_only());
        broker.trim_command_metrics_log_if_due(deadline());
        connection.pragma_update(None, "query_only", false).unwrap();
        assert!(!broker.store_ref().is_read_only());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), content);
        assert_eq!(next_due(&broker), None);

        // No time left in the calling run: due, but not run, not scheduled.
        broker.trim_command_metrics_log_if_due(Instant::now());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), content);
        assert_eq!(next_due(&broker), None);

        // A resume record that no longer matches the log (another inode) is
        // not resumed: its temporary is removed and the record cleared.
        let orphan = path.with_file_name(".command-metrics.jsonl-Orph4n");
        std::fs::write(&orphan, "staged").unwrap();
        let stale_resume = StagingResume {
            device: 0,
            inode: 0,
            fingerprint: String::new(),
            source_offset: 1,
            staged_bytes: 6,
            removed: 1,
            kept: 0,
            newest: None,
            cutoff,
            temporary: ".command-metrics.jsonl-Orph4n".into(),
            recorded_at_ms: crate::clock::epoch_ms(),
        };
        broker
            .store_ref()
            .meta_set(UNATTENDED_TRIM_RESUME_KEY, &stale_resume.to_json())
            .unwrap();

        broker.trim_command_metrics_log_if_due(deadline());
        assert!(!orphan.exists(), "the unmatched temporary is removed");
        assert_eq!(
            broker
                .store_ref()
                .meta_get(UNATTENDED_TRIM_RESUME_KEY)
                .unwrap()
                .as_deref(),
            Some(""),
            "a finished trim clears the resume record"
        );
        let after_ms = crate::clock::epoch_ms();
        if super::super::utc_day_floor_ms(after_ms) != super::super::utc_day_floor_ms(before_ms) {
            // The UTC day turned during the test and moved the cutoff.
            return;
        }
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{inside}{fresh}"),
            "the row one millisecond outside the window is removed"
        );
        let due = next_due(&broker).expect("the next trim is scheduled");
        assert!(
            (before_ms + UNATTENDED_TRIM_INTERVAL_MS..=after_ms + UNATTENDED_TRIM_INTERVAL_MS)
                .contains(&due),
            "a finished trim schedules the next one a day ahead: {due}"
        );

        // Not due again: a newly expired row stays until the next due time.
        let mut appended = OpenOptions::new().append(true).open(&path).unwrap();
        appended.write_all(outside.as_bytes()).unwrap();
        broker.trim_command_metrics_log_if_due(deadline());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{inside}{fresh}{outside}")
        );
        assert_eq!(next_due(&broker), Some(due));
    }

    #[cfg(unix)]
    fn timed_rows(count: u64) -> String {
        (1..=count)
            .map(|ts| format!("{{\"ts\":{ts},\"command\":\"status\"}}\n"))
            .collect()
    }

    #[cfg(unix)]
    #[test]
    fn byte_cap_cutoff_trims_an_oversized_log_to_the_target_keeping_the_newest_rows() {
        let root = tempfile::tempdir().unwrap();
        let content = timed_rows(1_000);
        let path = log(root.path(), &content);
        let max = content.len() as u64 - 1;
        let target = content.len() as u64 / 4;

        let cutoff = byte_cap_cutoff_if_over(&path, max, target)
            .unwrap()
            .expect("over the cap");
        let outcome =
            trim_expired_rows_unattended(root.path(), &path, cutoff, far_deadline()).unwrap();

        let rows = trimmed_rows(&outcome);
        let after = std::fs::read_to_string(&path).unwrap();
        assert!(
            content.ends_with(&after),
            "the newest rows are kept in order"
        );
        assert!(after.len() as u64 <= target, "at or under the target");
        assert!(after.len() as u64 > target - 64, "about the target is kept");
        assert_eq!(rows.removed + rows.kept, 1_000);
        assert_eq!(rows.kept as usize, after.lines().count());
        assert_eq!(temporaries(&path), Vec::<String>::new());
    }

    #[cfg(unix)]
    #[test]
    fn a_log_within_the_cap_adds_no_cutoff_and_is_untouched() {
        let root = tempfile::tempdir().unwrap();
        let content = timed_rows(100);
        let path = log(root.path(), &content);

        let cutoff =
            byte_cap_cutoff_if_over(&path, content.len() as u64, content.len() as u64 / 2).unwrap();

        assert_eq!(cutoff, None);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), content);
    }

    #[cfg(unix)]
    #[test]
    fn a_byte_cap_pass_interrupted_by_the_budget_resumes_and_finishes() {
        let root = tempfile::tempdir().unwrap();
        let content = timed_rows(1_000);
        let path = log(root.path(), &content);
        let max = content.len() as u64 - 1;
        let target = content.len() as u64 / 4;
        let cutoff = byte_cap_cutoff_if_over(&path, max, target)
            .unwrap()
            .expect("over the cap");

        // The first pass runs out of budget partway through the old rows and
        // keeps its staged temporary and a resume point.
        let resume = exhausted(stage_rows(&path, cutoff, None, Some(100)));
        assert!(resume.source_offset > 0);
        assert_eq!(temporaries(&path), vec![resume.temporary.clone()]);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            content,
            "unchanged"
        );

        // Writers append meanwhile; the next pass, with the log's new cap
        // cutoff, continues from the resume point and publishes.
        append(&path, "{\"ts\":5000,\"command\":\"status\"}\n");
        let later = byte_cap_cutoff_if_over(&path, max, target)
            .unwrap()
            .expect("still over the cap")
            .max(cutoff);
        let second = stage_rows(&path, later, Some(&resume), None);
        assert_eq!(second.resumed_from_bytes, resume.source_offset);
        let staged = second.result.unwrap_or_else(|done| panic!("{done:?}"));
        let outcome = publish_staged_rows(
            root.path(),
            &path,
            later,
            staged,
            3,
            Duration::ZERO,
            &mut |_| {},
        )
        .unwrap();

        trimmed_rows(&outcome);
        let after = std::fs::read_to_string(&path).unwrap();
        let all = format!("{content}{{\"ts\":5000,\"command\":\"status\"}}\n");
        assert!(all.ends_with(&after), "the newest rows are kept in order");
        assert!(
            after.len() as u64 <= target + 40,
            "about the target remains"
        );
        assert!(after.ends_with("{\"ts\":5000,\"command\":\"status\"}\n"));
        assert!(temporaries(&path).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn byte_cap_cutoff_needs_a_timestamped_row_after_the_seek_point() {
        let root = tempfile::tempdir().unwrap();
        let path = log(root.path(), &format!("{KEPT}{MALFORMED}{MALFORMED}"));

        assert_eq!(byte_cap_cutoff(&path, 1).unwrap(), None);
        assert_eq!(byte_cap_cutoff(&path, u64::MAX).unwrap(), None);
    }
}
