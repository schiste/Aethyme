//! The digest of the preparation sources.

use super::*;

pub(super) fn preparation_source_digest(
    root: &Path,
    config: &PreparationConfig,
    session_id: i64,
) -> Result<String, PreparationError> {
    preparation_source_digest_before(root, config, session_id, None)
}

pub(super) fn preparation_source_digest_before(
    root: &Path,
    config: &PreparationConfig,
    session_id: i64,
    deadline: Option<Instant>,
) -> Result<String, PreparationError> {
    preparation_source_digest_with(root, config, session_id, deadline, RuntimeKeys::Cached)
}

/// The preparation key: schema, platform, configuration, declared input
/// contents, and each runtime's probe output (see [`RuntimeKeys`]).
pub(super) fn preparation_source_digest_with(
    root: &Path,
    config: &PreparationConfig,
    session_id: i64,
    deadline: Option<Instant>,
    runtime_keys: RuntimeKeys<'_>,
) -> Result<String, PreparationError> {
    #[cfg(test)]
    SOURCE_DIGESTS_COMPUTED.with(|count| count.set(count.get() + 1));
    check_liveness_deadline(deadline)?;
    let mut hasher = Sha256::new();
    hasher.update(PREPARATION_SCHEMA_VERSION.to_le_bytes());
    hasher.update(std::env::consts::OS.as_bytes());
    hasher.update([0]);
    hasher.update(std::env::consts::ARCH.as_bytes());
    let config_bytes =
        serde_json::to_vec(config).map_err(|error| invalid_config(error.to_string()))?;
    check_liveness_deadline(deadline)?;
    hasher.update(config_bytes);
    let mut inputs = config
        .steps
        .iter()
        .flat_map(|step| step.inputs.iter())
        .collect::<Vec<_>>();
    inputs.sort();
    inputs.dedup();
    for relative in inputs {
        check_liveness_deadline(deadline)?;
        let path = root.join(relative);
        let (length, digest) = preparation_input_digest(&path, relative, deadline)?;
        hasher.update(relative.as_bytes());
        hasher.update(length.to_le_bytes());
        hasher.update(digest);
    }
    let mut probe_cache: Option<BTreeMap<String, package_store::CachedProbe>> = None;
    for runtime in &config.runtimes {
        check_liveness_deadline(deadline)?;
        let executable = resolve_runtime_executable_before(root, &runtime.command[0], deadline)?
            .ok_or_else(|| PreparationError::RuntimeProbe {
                name: runtime.name.clone(),
                session_id,
            })?;
        let canonical = executable
            .canonicalize()
            .map_err(|_| PreparationError::RuntimeProbe {
                name: runtime.name.clone(),
                session_id,
            })?;
        check_liveness_deadline(deadline)?;
        let metadata = fs::metadata(&canonical).map_err(|_| PreparationError::RuntimeProbe {
            name: runtime.name.clone(),
            session_id,
        })?;
        check_liveness_deadline(deadline)?;
        if !metadata.is_file() {
            return Err(PreparationError::RuntimeProbe {
                name: runtime.name.clone(),
                session_id,
            });
        }
        // The key holds the probe's output, not the executable's size and
        // modification time: a reinstall of the same version does not rekey,
        // and a runtime reached through another one (a Python probe run by
        // Node) rekeys when its output changes. A probe that is unverified
        // keys on the executable plus a per-run nonce (a fresh preparation)
        // or on the executable alone (a status read or sweep), which no
        // preparation record matches.
        hasher.update(runtime.name.as_bytes());
        hasher.update([0]);
        let identity = package_store::RuntimeIdentity {
            name: runtime.name.clone(),
            executable: Some(canonical.clone()),
            size: Some(metadata.len()),
            modified_ns: metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .and_then(|elapsed| u64::try_from(elapsed.as_nanos()).ok()),
            runtime_identity: None,
            probe_sha256: None,
            probe_summary: None,
            unverified_reason: None,
        };
        let verified_output = match &runtime_keys {
            RuntimeKeys::Probed { probes, .. } => probes
                .iter()
                .find(|probe| probe.name == runtime.name && probe.verified())
                .and_then(|probe| probe.probe_sha256.clone()),
            RuntimeKeys::Cached => {
                if probe_cache.is_none() {
                    probe_cache = Some(read_runtime_probe_cache(root, deadline));
                }
                probe_cache
                    .as_ref()
                    .and_then(|cache| {
                        cache.get(&package_store::probe_cache_key(
                            &runtime.name,
                            &runtime.command,
                            &identity,
                        ))
                    })
                    .map(|cached| cached.sha256.clone())
            }
        };
        match verified_output {
            Some(output) => {
                hasher.update(b"probe:");
                hasher.update(output.as_bytes());
            }
            None => {
                hasher.update(b"unverified:");
                hasher.update(canonical.to_string_lossy().as_bytes());
                hasher.update(identity.size.unwrap_or(0).to_le_bytes());
                hasher.update(identity.modified_ns.unwrap_or(0).to_le_bytes());
                if let RuntimeKeys::Probed { nonce, .. } = &runtime_keys {
                    hasher.update(nonce.as_bytes());
                }
            }
        }
        check_liveness_deadline(deadline)?;
    }
    check_liveness_deadline(deadline)?;
    Ok(format!("{:x}", hasher.finalize()))
}
