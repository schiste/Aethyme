//! Verifying a payload before it is used.

use super::*;

pub(super) fn verify_payload(payload: &Path, version: &str) -> Result<(), String> {
    verify_binary_version(&payload.join("aethyme"), "aethyme", version)?;
    verify_binary_version(
        &payload.join("aethyme-engine-cli"),
        "aethyme-engine-cli",
        version,
    )?;
    // A staged payload is verified, never put to work: no storage worker
    // and no inline eviction from this temporary copy.
    let output = Command::new(payload.join("aethyme"))
        .args(["broker", "quick-test"])
        .env(crate::storage_ledger::check::ENABLE_ENV, "0")
        .output()
        .map_err(|error| format!("run staged aethyme broker quick-test: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "staged aethyme broker quick-test failed: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(())
}

pub(super) fn verify_public_pair(receipt: &InstallReceipt, version: &str) -> Result<(), String> {
    verify_binary_version(&receipt.router_path, "aethyme", version)?;
    verify_binary_version(&receipt.engine_path, "aethyme-engine-cli", version)
}

fn verify_binary_version(path: &Path, name: &str, version: &str) -> Result<(), String> {
    let output = Command::new(path)
        .arg("--version")
        .env(crate::storage_ledger::check::ENABLE_ENV, "0")
        .output()
        .map_err(|error| format!("run {} --version: {error}", path.display()))?;
    if !output.status.success() {
        return Err(format!("{name} --version failed"));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    if stdout.split_whitespace().nth(1) != Some(version) {
        return Err(format!(
            "{name} version does not match manifest {version}: {}",
            stdout.trim()
        ));
    }
    Ok(())
}

pub(super) fn verify_archive_members(archive: &Path) -> Result<(), String> {
    let output = run_tar(&["-tzf"], archive, None)?;
    let members = output
        .lines()
        .map(|line| line.strip_prefix("./").unwrap_or(line))
        .collect::<Vec<_>>();
    if members != ["aethyme", "aethyme-engine-cli"] {
        return Err(format!(
            "release archive contains unexpected paths: {members:?}"
        ));
    }
    Ok(())
}
