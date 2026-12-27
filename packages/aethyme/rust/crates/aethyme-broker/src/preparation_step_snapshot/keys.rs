//! The key of a step snapshot.

use super::*;

/// The key a step's snapshot is stored under, or why none can be formed. The
/// step's outputs are not part of the contents: they are what the key
/// stands for.
pub(crate) fn step_key(
    root: &Path,
    step: &PreparationStep,
    runtimes: &[RuntimeIdentity],
) -> Result<String, MissReason> {
    let mut hasher = Sha256::new();
    hasher.update(KEY_DOMAIN);
    hasher.update(std::env::consts::OS.as_bytes());
    hasher.update([0]);
    hasher.update(std::env::consts::ARCH.as_bytes());
    hasher.update([0]);
    let definition = serde_json::to_vec(step).map_err(|_| MissReason::NoKey)?;
    hasher.update(definition);
    let mut inputs = step.inputs.iter().collect::<Vec<_>>();
    inputs.sort();
    inputs.dedup();
    for relative in inputs {
        let (length, digest) =
            super::super::preparation_input_digest(&root.join(relative), relative, None)
                .map_err(|_| MissReason::NoKey)?;
        hasher.update(relative.as_bytes());
        hasher.update(length.to_le_bytes());
        hasher.update(digest);
    }
    let mut runtimes = runtimes.iter().collect::<Vec<_>>();
    runtimes.sort_by(|left, right| left.name.cmp(&right.name));
    for runtime in runtimes {
        let Some(probe) = runtime.probe_sha256.as_ref().filter(|_| runtime.verified()) else {
            return Err(MissReason::UnverifiedRuntime);
        };
        hasher.update(runtime.name.as_bytes());
        hasher.update([0]);
        hasher.update(probe.as_bytes());
        hasher.update([0]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub(super) fn snapshots_dir(store: &Path) -> PathBuf {
    store.join(SNAPSHOT_DIR)
}

pub(super) fn trimmed(output: &str) -> &str {
    output.trim_end_matches(['/', '\\'])
}
