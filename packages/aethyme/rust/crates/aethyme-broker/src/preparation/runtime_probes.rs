//! Identifying runtimes.

use super::*;

/// Each declared runtime's executable, resolved as the preparation digest
/// resolves it (canonical path) with its size and modification time. Cheap:
/// no probe runs, so status reads can use it.
pub(super) fn runtime_identities(
    root: &Path,
    config: &PreparationConfig,
) -> Vec<package_store::RuntimeIdentity> {
    config
        .runtimes
        .iter()
        .map(|runtime| {
            let executable = resolve_runtime_executable_before(root, &runtime.command[0], None)
                .ok()
                .flatten()
                .and_then(|path| path.canonicalize().ok());
            let metadata = executable.as_ref().and_then(|path| fs::metadata(path).ok());
            package_store::RuntimeIdentity {
                name: runtime.name.clone(),
                size: metadata.as_ref().map(fs::Metadata::len),
                modified_ns: metadata
                    .as_ref()
                    .and_then(|metadata| metadata.modified().ok())
                    .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                    .and_then(|elapsed| u64::try_from(elapsed.as_nanos()).ok()),
                executable,
                runtime_identity: None,
                probe_sha256: None,
                probe_summary: None,
                unverified_reason: None,
            }
        })
        .collect()
}

/// Resolve every declared runtime and run its probe (bounded by
/// [`package_store::RUNTIME_PROBE_TIMEOUT`]) on exactly the resolved file,
/// in the checkout, with the environment the preparation steps inherit. A
/// probe that cannot start, fails or times out is `unverified`, with why.
pub(super) fn run_runtime_probes(
    root: &Path,
    config: &PreparationConfig,
) -> Vec<package_store::RuntimeIdentity> {
    let mut identities = runtime_identities(root, config);
    for (identity, runtime) in identities.iter_mut().zip(&config.runtimes) {
        let started = Instant::now();
        let result = match identity.executable.as_deref() {
            Some(executable) => package_store::run_runtime_probe(
                root,
                executable,
                &runtime.command,
                package_store::RUNTIME_PROBE_TIMEOUT,
            ),
            None => Err("the runtime executable could not be resolved".into()),
        };
        let elapsed = started.elapsed();
        crate::phase_telemetry::add("runtime_probe", elapsed);
        match result {
            Ok(output) => {
                if elapsed >= package_store::RUNTIME_PROBE_SLOW {
                    crate::phase_telemetry::add("runtime_probe_slow", elapsed);
                }
                identity.runtime_identity = Some(package_store::RuntimeIdentityState::Verified);
                identity.probe_sha256 = Some(output.sha256);
                identity.probe_summary = output.summary;
            }
            Err(reason) => {
                crate::phase_telemetry::add("runtime_probe_unverified", Duration::ZERO);
                eprintln!(
                    "warning: aethyme runtime probe {:?} is unverified: {reason}; this preparation is keyed so no other run reuses it, and the next one probes again",
                    runtime.name
                );
                identity.runtime_identity = Some(package_store::RuntimeIdentityState::Unverified);
                identity.unverified_reason = Some(reason);
            }
        }
    }
    identities
}
