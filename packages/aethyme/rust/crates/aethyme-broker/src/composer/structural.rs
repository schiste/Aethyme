//! Explicit external HTML merge profile. Tool identity and observed fallback
//! travel with each recipe; a clean result grants no verification authority.

use super::{ComposeError, io};
use crate::bounded_output::{LimitedOutput, output_limited};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

mod engine;
mod merge;
mod method;

use merge::receive_tool_bytes;
use method::digest;
use method::selected_method;
pub(crate) use method::supports;
use method::timed_fallback;

pub const HTML_PROFILE: &str = "aethyme.compose.mergiraf-html/experimental-v1";

pub const MERGIRAF_VERSION: &str = "0.19.1";

// Released macOS binaries include the supported grammars and exceed 64 MiB.
// Acquisition still reads at most this finite limit plus one byte.
const TOOL_LIMIT: usize = 128 * 1024 * 1024;

const INPUT_LIMIT: usize = 4 * 1024 * 1024;

const OUTPUT_LIMIT: usize = 8 * 1024 * 1024;

/// A privately copied, hash-checked external executable. No Git configuration,
/// attributes, refs or shared tool installation is modified by this profile.
pub struct MergirafEngine {
    root: tempfile::TempDir,
    executable: PathBuf,
    sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum MergeMethod {
    LineBased,
    StructuredResolution,
    FullyStructured,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MergeObservation {
    pub path: String,
    pub method: MergeMethod,
    pub timed_fallback: bool,
    pub exit_code: Option<i32>,
    pub base_sha256: String,
    pub current_sha256: String,
    pub result_sha256: String,
    pub output_sha256: String,
    pub diagnostic_sha256: String,
    /// Bounded execution evidence, separate from the deterministic recipe.
    pub diagnostic: String,
}

pub(crate) struct EngineMerge {
    pub bytes: Option<Vec<u8>>,
    pub observation: MergeObservation,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_method_requires_one_exact_selected_result() {
        assert_eq!(
            selected_method("DEBUG Selected best merge: fully_structured"),
            MergeMethod::FullyStructured
        );
        assert_eq!(
            selected_method("attempted fully_structured"),
            MergeMethod::Unknown
        );
        assert_eq!(
            selected_method(
                "Selected best merge: line_based\nSelected best merge: fully_structured"
            ),
            MergeMethod::Unknown
        );
        assert_eq!(
            selected_method("Selected best merge: future_mode"),
            MergeMethod::Unknown
        );
    }

    #[test]
    fn only_a_timeout_diagnostic_is_timed_fallback() {
        assert!(timed_fallback(
            "WARN structured merge took too long, falling back to Git"
        ));
        assert!(!timed_fallback(
            "input is not valid UTF-8, falling back to Git"
        ));
        assert!(!timed_fallback(
            "conflict markers present, falling back to Git"
        ));
    }

    #[test]
    fn grammar_boundary_is_only_html_extensions() {
        assert!(supports(b"src/component.HTML"));
        assert!(!supports(b"src/component.ts"));
        assert!(!supports(b"src/html"));
    }

    #[test]
    fn wrong_identity_cannot_launch_an_engine() {
        let executable = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(executable.path(), b"not an engine").unwrap();
        assert!(MergirafEngine::pin(executable.path(), &"0".repeat(64)).is_err());
        assert!(MergirafEngine::pin(Path::new("mergiraf"), &"0".repeat(64)).is_err());
    }

    #[test]
    #[cfg(unix)]
    fn executable_fifo_is_refused_without_waiting_for_a_writer() {
        let root = tempfile::tempdir().unwrap();
        let fifo = root.path().join("engine");
        assert!(
            Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );
        let started = std::time::Instant::now();
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let result = MergirafEngine::pin(&fifo, &"0".repeat(64))
                .err()
                .map(|e| e.to_string());
            crate::warn_unrecorded("deliver FIFO admission test result", sender.send(result));
        });
        assert!(
            receiver
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .unwrap()
                .contains("must be a regular file"),
            "FIFO regular-file admission guard"
        );
        assert!(started.elapsed() < Duration::from_secs(1));
    }
    #[cfg(unix)]
    fn control_tool(root: &Path, diagnostic: &str, version: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let tool = root.join("synthetic-tool");
        let script = format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then printf '%s\\n' '{version}'; exit 0; fi\nprintf '%s\\n' '{diagnostic}' >&2\nprintf 'control-output\\n'\n"
        );
        std::fs::write(&tool, script).unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o700)).unwrap();
        tool
    }
    #[test]
    #[cfg(unix)]
    fn wrong_digest_of_a_runnable_tool_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let tool = control_tool(
            root.path(),
            "Selected best merge: fully_structured",
            "mergiraf 0.19.1",
        );
        let good = digest(&std::fs::read(&tool).unwrap());
        MergirafEngine::pin(&tool, &good).unwrap();
        assert!(
            MergirafEngine::pin(&tool, &"0".repeat(64)).is_err(),
            "runnable tool wrong digest must refuse"
        );
    }
    #[test]
    fn acquisition_deadline_precedes_a_finite_delayed_reader() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            crate::warn_unrecorded("deliver delayed control bytes", sender.send(Ok(vec![1])));
        });
        let observed = receive_tool_bytes(
            receiver,
            Duration::from_millis(5),
            Path::new("<delayed-control>"),
        );
        worker.join().unwrap();
        assert!(
            observed.is_err(),
            "tool acquisition deadline must refuse delayed bytes"
        );
    }
    #[test]
    #[cfg(unix)]
    fn acquired_copy_survives_original_path_replacement() {
        let root = tempfile::tempdir().unwrap();
        let tool = control_tool(
            root.path(),
            "Selected best merge: line_based",
            "mergiraf 0.19.1",
        );
        let good = digest(&std::fs::read(&tool).unwrap());
        let engine = MergirafEngine::pin(&tool, &good).unwrap();
        std::fs::write(&tool, "#!/bin/sh\nexit 77\n").unwrap();
        let merged = engine
            .merge(b"page.html", b"base", b"current", b"result")
            .unwrap();
        assert_eq!(
            merged.bytes.unwrap(),
            b"control-output\n",
            "acquired bytes remain executable identity"
        );
        assert_eq!(merged.observation.method, MergeMethod::LineBased);
    }
    #[test]
    #[cfg(unix)]
    fn actual_observation_binds_selected_diagnostic_and_all_roles() {
        for (diagnostic, method) in [
            ("Selected best merge: line_based", MergeMethod::LineBased),
            (
                "Selected best merge: fully_structured",
                MergeMethod::FullyStructured,
            ),
            ("attempted fully_structured", MergeMethod::Unknown),
            (
                "Selected best merge: line_based\nSelected best merge: fully_structured",
                MergeMethod::Unknown,
            ),
        ] {
            let root = tempfile::tempdir().unwrap();
            let tool = control_tool(root.path(), diagnostic, "mergiraf 0.19.1");
            let good = digest(&std::fs::read(&tool).unwrap());
            let engine = MergirafEngine::pin(&tool, &good).unwrap();
            let merged = engine
                .merge(b"page.html", b"base", b"current", b"result")
                .unwrap();
            let o = merged.observation;
            assert_eq!(
                o.method, method,
                "actual method comes from selected diagnostic"
            );
            assert!(!o.timed_fallback, "unrelated control is not timed fallback");
            assert_eq!(o.base_sha256, digest(b"base"));
            assert_eq!(o.current_sha256, digest(b"current"));
            assert_eq!(o.result_sha256, digest(b"result"));
            assert_eq!(o.output_sha256, digest(b"control-output\n"));
            assert_eq!(
                o.diagnostic_sha256,
                digest(format!("{diagnostic}\n").as_bytes())
            );
        }
    }
    #[test]
    #[cfg(unix)]
    fn wrong_version_and_symlink_cannot_admit_a_control_tool() {
        let root = tempfile::tempdir().unwrap();
        let tool = control_tool(
            root.path(),
            "Selected best merge: fully_structured",
            "mergiraf 99.0.0",
        );
        let good = digest(&std::fs::read(&tool).unwrap());
        assert!(
            MergirafEngine::pin(&tool, &good).is_err(),
            "correct hash wrong version must refuse"
        );
        let tool = control_tool(
            root.path(),
            "Selected best merge: fully_structured",
            "mergiraf 0.19.1",
        );
        let good = digest(&std::fs::read(&tool).unwrap());
        let link = root.path().join("tool-link");
        std::os::unix::fs::symlink(&tool, &link).unwrap();
        assert!(
            MergirafEngine::pin(&link, &good).is_err(),
            "tool symlink must refuse"
        );
    }
}
