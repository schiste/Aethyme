//! The disposable export of the head revision an adapter runs in.

use std::path::{Path, PathBuf};

/// Export `head` into a fresh directory under `scratch` (`git archive`).
pub(super) fn export_head(checkout: &Path, head: &str, scratch: &Path) -> Result<PathBuf, String> {
    let target = scratch.join(format!("proof-checkout-{}", crate::clock::epoch_ms()));
    std::fs::create_dir_all(&target)
        .map_err(|error| format!("cannot create {}: {error}", target.display()))?;
    let mut archive = crate::git::git_command();
    archive
        .current_dir(checkout)
        .args(["archive", "--format=tar", head])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let _span = crate::phase_telemetry::subprocess_span(&archive);
    let mut archive = archive
        .spawn()
        .map_err(|error| format!("cannot run git archive: {error}"))?;
    let stdout = archive.stdout.take().ok_or("git archive has no stdout")?;
    let extracted = std::process::Command::new("tar")
        .arg("-x")
        .arg("-C")
        .arg(&target)
        .stdin(stdout)
        .status();
    let archived = archive.wait();
    match (archived, extracted) {
        (Ok(a), Ok(t)) if a.success() && t.success() => Ok(target),
        _ => {
            let _ = std::fs::remove_dir_all(&target);
            Err(format!("cannot export {head} for the adapter"))
        }
    }
}
