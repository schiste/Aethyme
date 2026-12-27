//! Per-component logs (#1222, #1522).
//!
//! Every component's runtime stdout and stderr go to
//! `<host state>/environments/<env_id>/<component>.log`. Each hook phase
//! (`build`, `provision`, `template`, `stop`, `destroy`) writes its own
//! `<component>.<phase>.log` beside it, so the output of a long build never
//! buries the dev server's. A component that fails its health check is
//! otherwise undebuggable by the agent that started it.
//!
//! Aethyme's own `[aethyme]` lines carry an RFC 3339 timestamp, and every hook
//! run starts with a `<label>: started` marker, so a run lines up with the
//! environment's history and `env logs --run last` can select it.
//!
//! Logs are size-capped: past `max_bytes` a log is rotated to `.log.1`, older
//! rotations shift up, and at most `keep` of them are kept (host
//! `environments.toml`, `[logs]`; default 8 MiB and 1). They are removed with
//! the environment.

#[cfg(test)]
use super::store::valid_env_id;
use serde::Serialize;
#[cfg(test)]
use std::fs::{self};
#[cfg(test)]
use std::path::Path;
use std::path::PathBuf;

mod markers;
mod paths;
mod phase_paths;
mod reading;
mod rotation;
mod runs;

use markers::starts_run;
pub use markers::{marker_prefix, stamp_markers};
pub use paths::{environment_directory, environments_directory, log_path};
pub use phase_paths::{phase_file_name, phase_log_path, retention};
pub use reading::{remove_environment_directory, tail, tail_last_run};
use rotation::rotated;
pub use rotation::{open_for_append, open_for_append_with, rotate_if_needed};
pub use runs::with_log;

/// Default per-file cap before rotation.
pub const LOG_CAP_BYTES: u64 = 8 * 1024 * 1024;

/// Default number of rotated files kept per log.
pub const DEFAULT_LOG_KEEP: u32 = 1;

/// Most bytes read from the end of a log to answer a tail.
const TAIL_WINDOW_BYTES: u64 = 256 * 1024;

pub const ENVIRONMENTS_DIRECTORY: &str = "environments";

/// The runtime log's phase name.
pub const RUN_PHASE: &str = "run";

/// Hook phases with a log of their own.
pub const HOOK_PHASES: &[&str] = &["build", "provision", "template", "stop", "destroy"];

/// How large one log grows and how many rotations are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogRetention {
    pub max_bytes: u64,
    /// Rotated files kept; zero discards a full log instead of rotating it.
    pub keep: u32,
}

/// Where a hook run's output begins in its log, for history entries that
/// point at the output of a failure (#1522).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LogRun {
    pub path: PathBuf,
    /// Byte offset of the run's start marker.
    pub offset: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_are_timestamped_and_hook_output_is_not() {
        let text =
            "[aethyme] api: build: started\npip install x\n[aethyme] api: build: exit status: 0\n";
        let stamped = stamp_markers(text, 1_794_096_000_123);
        assert_eq!(
            stamped,
            "[aethyme 2026-11-08T00:00:00.123Z] api: build: started\npip install x\n[aethyme 2026-11-08T00:00:00.123Z] api: build: exit status: 0\n"
        );
    }

    #[test]
    fn rotation_keeps_the_configured_number_of_generations() {
        let directory = tempfile::tempdir().unwrap();
        let log = directory.path().join("api.log");
        let retention = LogRetention {
            max_bytes: 4,
            keep: 2,
        };
        for round in 0..4 {
            fs::write(&log, format!("round {round}")).unwrap();
            rotate_if_needed(&log, retention).unwrap();
        }
        assert!(!log.exists());
        assert_eq!(fs::read_to_string(rotated(&log, 1)).unwrap(), "round 3");
        assert_eq!(fs::read_to_string(rotated(&log, 2)).unwrap(), "round 2");
        assert!(!rotated(&log, 3).exists(), "older generations are dropped");

        fs::write(&log, "small").unwrap();
        rotate_if_needed(
            &log,
            LogRetention {
                max_bytes: 100,
                keep: 2,
            },
        )
        .unwrap();
        assert!(log.exists(), "under the cap nothing rotates");

        rotate_if_needed(
            &log,
            LogRetention {
                max_bytes: 1,
                keep: 0,
            },
        )
        .unwrap();
        assert!(!log.exists(), "keep = 0 discards a full log");
        assert!(
            !rotated(&log, 1).exists() && !rotated(&log, 2).exists(),
            "a lowered keep drops generations beyond it"
        );
    }

    #[test]
    fn the_last_run_starts_at_its_marker() {
        let directory = tempfile::tempdir().unwrap();
        let log = directory.path().join("api.build.log");
        fs::write(
            &log,
            "[aethyme t1] api: build: started\nold output\n[aethyme t2] api: build: started\nnew output\n[aethyme t3] api: build: exit status: 1\n",
        )
        .unwrap();
        assert_eq!(
            tail_last_run(&log, 50).unwrap(),
            vec![
                "[aethyme t2] api: build: started",
                "new output",
                "[aethyme t3] api: build: exit status: 1"
            ]
        );
        assert_eq!(tail(&log, 2).unwrap().len(), 2);
    }

    #[test]
    fn only_known_phases_have_a_log_path() {
        let root = Path::new("/h/environments");
        let id = "env-0123456789ab";
        if valid_env_id(id) {
            assert_eq!(
                phase_log_path(root, id, "api", "build").unwrap(),
                root.join(id).join("api.build.log")
            );
            assert_eq!(
                log_path(root, id, "api").unwrap(),
                root.join(id).join("api.log")
            );
            assert!(phase_log_path(root, id, "api", "../x").is_none());
        }
    }
}
