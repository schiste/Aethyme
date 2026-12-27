//! What `advanced trust` reports and records.

use super::*;

/// The main checkout of the repository containing `dir`, and the root of the
/// checkout `dir` is in.
fn locate(dir: &Path) -> Result<(PathBuf, PathBuf), BrokerOpError> {
    let checkout = GitRepo::discover(dir)?;
    let main_root = checkout.main_root()?;
    Ok((main_root, checkout.root().to_path_buf()))
}

/// Read-only trust state for the repository containing `dir`.
pub(crate) fn status(dir: &Path) -> Result<GateTrustStatus, BrokerOpError> {
    let (main_root, checkout_root) = locate(dir)?;
    let path = record_path(&main_root)?;
    let trusted_policies = read_record(&path)?
        .map(|record| record.trusted)
        .unwrap_or_default();
    let mut sources = policy_sources(&main_root, &checkout_root, &trusted_policies)?;
    sources.extend(environment::sources(&main_root, &checkout_root)?);
    let trusted = sources.iter().all(|source| source.trusted);
    Ok(GateTrustStatus {
        schema_version: RECORD_SCHEMA_VERSION,
        repository: main_root.to_string_lossy().into_owned(),
        record_path: path.to_string_lossy().into_owned(),
        trusted,
        next_action: (!trusted).then(|| trust_command(&checkout_root)),
        sources,
        trusted_policies,
    })
}

/// Record every untrusted source of the repository containing `dir`.
/// The caller has already shown them to a human and obtained approval.
pub(crate) fn trust(
    dir: &Path,
    source: &str,
    shown: &[PolicySource],
) -> Result<GateTrustReport, BrokerOpError> {
    let current = status(dir)?;
    let main_root = PathBuf::from(&current.repository);
    let sources = environment::as_shown(current.sources, shown).ok_or_else(|| {
        BrokerOpError::InvalidCoordinatedOperation {
            reason: "the commands changed after they were shown, so nothing was recorded; \
                     run the command again and read them"
                .into(),
        }
    })?;
    let recorded = sources
        .iter()
        .filter(|entry| !entry.trusted)
        .map(|entry| entry.policy.policy_sha256.clone())
        .collect::<Vec<_>>();
    if !recorded.is_empty() {
        environment::record_pending(&main_root, dir, &sources, source)?;
        if let Ok(Some(mut store)) = BrokerStore::open_current_in_repo(&main_root) {
            for digest in &recorded {
                crate::warn_unrecorded(
                    "record the gate policy trust event",
                    store.append_event(
                        crate::events::GATE_POLICY_TRUSTED,
                        None,
                        Some(&crate::events::gate_policy_trust_payload(digest, source)),
                    ),
                );
            }
        }
    }
    let after = status(dir)?;
    Ok(GateTrustReport {
        schema_version: RECORD_SCHEMA_VERSION,
        repository: after.repository,
        record_path: after.record_path,
        source: source.to_string(),
        recorded,
        sources: after.sources,
    })
}
