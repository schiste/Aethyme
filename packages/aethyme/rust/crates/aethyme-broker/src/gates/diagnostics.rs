//! Writing diagnostics and keeping failed logs.

use super::*;

/// A protected shared broker database changed schema while a gate ran.
#[derive(Debug)]
pub(super) struct HostBrokerDatabaseChanged {
    pub(super) before: Vec<(PathBuf, Option<i64>)>,
    pub(super) after: Vec<(PathBuf, Option<i64>)>,
}

impl std::fmt::Display for HostBrokerDatabaseChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let version = |v: &Option<i64>| v.map_or("absent".to_string(), |v| v.to_string());
        for ((database, before), (_, after)) in self.before.iter().zip(&self.after) {
            if before != after {
                write!(
                    f,
                    "shared broker database {} changed schema from {} to {} while the gate ran; \
                     the verdict is discarded (#361)",
                    database.display(),
                    version(before),
                    version(after)
                )?;
            }
        }
        Ok(())
    }
}

impl std::error::Error for HostBrokerDatabaseChanged {}

pub(super) fn write_gate_diagnostic(path: &Path, message: &str) -> Result<(), std::io::Error> {
    append_gate_diagnostic(path, message, true)
}

pub(super) fn append_gate_diagnostic(
    path: &Path,
    message: &str,
    create: bool,
) -> Result<(), std::io::Error> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.append(true).write(true).create(create);
    let mut file = options.open(path)?;
    let remaining = bounded_log::MAX_LOG_BYTES.saturating_sub(file.metadata()?.len());
    let keep = usize::try_from(remaining)
        .unwrap_or(usize::MAX)
        .min(message.len());
    file.write_all(&message.as_bytes()[..keep])
}

/// Give a failing gate log a name no later run can reuse.
///
/// Gate logs are named after `(gate, tree, worker)`, which is stable across
/// re-runs of the same tree -- exactly the case where both logs matter. A fail
/// followed by a pass on an unchanged tree is the signature of a flake, and
/// letting the pass overwrite the fail leaves no evidence it ever happened.
/// Passing runs keep the generic name so the directory stays bounded.
///
/// A rename that cannot happen is not worth failing a gate over, so the
/// original path is returned and the result still points at a real file.
pub(super) fn preserve_failed_gate_log(log_path: &Path, status: GateStatus) -> PathBuf {
    if status == GateStatus::Pass {
        return log_path.to_path_buf();
    }
    let Some(stem) = log_path.file_stem().and_then(|stem| stem.to_str()) else {
        return log_path.to_path_buf();
    };
    let preserved = log_path.with_file_name(format!("{stem}.fail-{}.log", epoch_ms()));
    match std::fs::rename(log_path, &preserved) {
        Ok(()) => preserved,
        Err(_) => log_path.to_path_buf(),
    }
}
