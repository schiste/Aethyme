//! Probing tool versions.

use super::*;

#[derive(Serialize)]
pub(super) struct ProfileFingerprint {
    pub(super) schema_version: u32,
    pub(super) os: &'static str,
    pub(super) architecture: &'static str,
    pub(super) environment: BTreeMap<String, Option<Vec<u8>>>,
    pub(super) tools: BTreeMap<String, ToolVersionFingerprint>,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(super) enum ToolVersionFingerprint {
    Present {
        exit_code: i32,
        stdout: Vec<u8>,
        stderr: Vec<u8>,
    },
    Missing,
    Unavailable {
        reason: String,
    },
}

pub(super) struct ProbeObservation {
    pub(super) result: Result<ToolVersionFingerprint, String>,
    pub(super) writers_quiescent: bool,
}

pub(super) fn probe_version(
    probe: &ToolProbe,
    gate_cwd: &Path,
    subprocess_path: Option<&OsStr>,
) -> ProbeObservation {
    let mut command = Command::new(probe.program);
    command.current_dir(gate_cwd).args(probe.args);
    if let Some(path) = subprocess_path {
        command.env("PATH", path);
    }
    let (result, writers_quiescent) = match crate::bounded_output::output_limited_in_owned_group(
        &mut command,
        PROBE_BUDGET,
        PROBE_MAX_STREAM_BYTES,
    ) {
        Ok(crate::bounded_output::LimitedOutput::Deadline) => (Err("timed out".into()), true),
        Ok(crate::bounded_output::LimitedOutput::OutputLimit) => {
            (Err("output exceeded 16 KiB per stream".into()), true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            (Ok(ToolVersionFingerprint::Missing), true)
        }
        #[cfg(not(unix))]
        Err(error) if error.kind() == std::io::ErrorKind::Unsupported => {
            (Err(format!("spawn {}: {}", error.kind(), error)), true)
        }
        Err(error) => (Err(format!("spawn {}: {}", error.kind(), error)), false),
        Ok(crate::bounded_output::LimitedOutput::Completed(output)) => (
            Ok(ToolVersionFingerprint::Present {
                exit_code: output.status.code().unwrap_or(-1),
                stdout: output.stdout,
                stderr: output.stderr,
            }),
            true,
        ),
    };
    ProbeObservation {
        result,
        writers_quiescent,
    }
}

pub(super) fn digest(input: &ProfileFingerprint) -> String {
    let encoded = serde_json::to_vec(input).expect("profile fingerprint is serializable");
    format!("sha256:{:x}", Sha256::digest(encoded))
}
