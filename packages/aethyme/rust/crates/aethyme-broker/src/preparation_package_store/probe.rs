//! Probing a runtime.

use super::*;

/// What a successful probe produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RuntimeProbeOutput {
    pub(crate) sha256: String,
    pub(crate) summary: Option<String>,
}

/// A version-shaped extract of `output`'s first non-empty line, so a probe
/// that prints a secret never puts it in a record, a report or a metric.
pub(crate) fn probe_summary(output: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(output);
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    let summary = line
        .chars()
        .filter(|character| character.is_ascii_alphanumeric() || " ._+:/()-".contains(*character))
        .take(64)
        .collect::<String>();
    (!summary.trim().is_empty()).then(|| summary.trim().to_owned())
}

/// Run one declared runtime probe: execute exactly `executable` (the
/// canonical file the preparation digest resolved, never re-resolved through
/// `PATH`) with `command[0]` as its `argv[0]` and `command[1..]` as its
/// arguments, in `root`, with the broker's environment, which is the
/// environment preparation steps inherit. Standard input is closed and
/// standard error discarded. The probe runs in its own process group, which
/// is killed at `timeout`. Any non-zero exit, timeout, oversized output, or
/// an output pipe still held open after exit is a failure (`Err(reason)`).
pub(crate) fn run_runtime_probe(
    root: &Path,
    executable: &Path,
    command: &[String],
    timeout: std::time::Duration,
) -> Result<RuntimeProbeOutput, String> {
    use sha2::{Digest, Sha256};
    use std::process::{Command, Stdio};

    let (program, arguments) = command
        .split_first()
        .ok_or_else(|| "the probe command is empty".to_owned())?;
    if !executable.is_absolute() || !is_executable_file(executable) {
        return Err(format!(
            "{} is not an executable regular file",
            executable.display()
        ));
    }
    let mut builder = Command::new(executable);
    builder
        .args(arguments)
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        builder.arg0(program).process_group(0);
    }
    #[cfg(not(unix))]
    let _program = program;
    let mut child = builder
        .spawn()
        .map_err(|error| format!("the probe could not start: {error}"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "the probe's output pipe is unavailable".to_owned())?;
    let outcome = collect_probe_output(&mut child, stdout, timeout);
    match outcome {
        Ok((Some(0), output)) => {
            let mut hasher = Sha256::new();
            hasher.update(&output);
            Ok(RuntimeProbeOutput {
                sha256: format!("{:x}", hasher.finalize()),
                summary: probe_summary(&output),
            })
        }
        Ok((status, _)) => Err(match status {
            Some(code) => format!("the probe exited with status {code}"),
            None => "the probe was terminated by a signal".to_owned(),
        }),
        Err(reason) => Err(reason),
    }
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        metadata.is_file()
    }
}
