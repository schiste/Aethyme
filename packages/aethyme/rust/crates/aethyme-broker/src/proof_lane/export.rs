//! The disposable export of the head revision an adapter runs in.

use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::{Duration, Instant};

/// Longest `git archive | tar -x` may take before the export is abandoned.
const EXPORT_TIMEOUT: Duration = Duration::from_secs(120);

/// Export `head` into a fresh directory under `scratch` (`git archive`).
pub(super) fn export_head(checkout: &Path, head: &str, scratch: &Path) -> Result<PathBuf, String> {
    export_within(checkout, head, scratch, EXPORT_TIMEOUT)
}

/// [`export_head`] with an explicit deadline; both processes are killed and
/// the half-extracted directory removed when it passes.
pub(super) fn export_within(
    checkout: &Path,
    head: &str,
    scratch: &Path,
    timeout: Duration,
) -> Result<PathBuf, String> {
    let _span = crate::phase_telemetry::span("proof_export_head");
    let deadline = Instant::now() + timeout;
    let target = scratch.join(format!("proof-checkout-{}", crate::clock::epoch_ms()));
    std::fs::create_dir_all(&target)
        .map_err(|error| format!("cannot create {}: {error}", target.display()))?;
    let mut archive = crate::git::git_command();
    archive
        .current_dir(checkout)
        .args(["archive", "--format=tar", head])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let _git_span = crate::phase_telemetry::subprocess_span(&archive);
    let mut archive = archive
        .spawn()
        .map_err(|error| format!("cannot run git archive: {error}"))?;
    let stdout = archive.stdout.take().ok_or("git archive has no stdout")?;
    let extract = std::process::Command::new("tar")
        .arg("-x")
        .arg("-C")
        .arg(&target)
        .stdin(stdout)
        .spawn();
    let outcome = match extract {
        Ok(mut tar) => wait_both(&mut archive, &mut tar, deadline),
        Err(error) => {
            let _ = archive.kill();
            let _ = archive.wait();
            Err(format!("cannot run tar: {error}"))
        }
    };
    outcome.map(|()| target.clone()).inspect_err(|_| {
        let _ = std::fs::remove_dir_all(&target);
    })
}

fn wait_both(archive: &mut Child, tar: &mut Child, deadline: Instant) -> Result<(), String> {
    loop {
        if Instant::now() >= deadline {
            let _ = archive.kill();
            let _ = tar.kill();
            let _ = archive.wait();
            let _ = tar.wait();
            return Err("the export of the head revision timed out".into());
        }
        match (archive.try_wait(), tar.try_wait()) {
            (Ok(Some(archived)), Ok(Some(extracted))) => {
                return if archived.success() && extracted.success() {
                    Ok(())
                } else {
                    Err("cannot export the head revision for the adapter".into())
                };
            }
            (Err(error), _) | (_, Err(error)) => {
                let _ = archive.kill();
                let _ = tar.kill();
                let _ = archive.wait();
                let _ = tar.wait();
                return Err(format!("cannot wait for the export: {error}"));
            }
            _ => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}
