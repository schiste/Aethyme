//! Advice about recovery archives and the budget file.

use super::*;

/// Advice for repositories whose recovery archives stay over their bound
/// because the archives hold work that exists nowhere else (never removed
/// for size).
pub(crate) fn recovery_archive_bound_advice(
    usage: &BTreeMap<String, super::super::RecoveryArchiveUsage>,
) -> Option<crate::StatusAdvice> {
    let over: Vec<&super::super::RecoveryArchiveUsage> = usage
        .values()
        .filter(|usage| usage.over_bound && usage.unique_kept_over_bound > 0)
        .collect();
    if over.is_empty() {
        return None;
    }
    let unique: usize = over.iter().map(|usage| usage.unique_kept_over_bound).sum();
    let sessions: Vec<i64> = over
        .iter()
        .flat_map(|usage| usage.unique_kept_sessions.iter().copied())
        .collect();
    Some(crate::StatusAdvice {
        id: "storage.recovery-archives-over-bound",
        severity: crate::StatusAdviceSeverity::Warning,
        reason: "recovery archives holding work that exists nowhere else are never removed for size; restore and land that work, or raise [cleanup] recovery_archive_bound_gib",
        summary: format!(
            "{} repositor{} over the recovery archive bound with {unique} archive(s) of unique work kept",
            over.len(),
            if over.len() == 1 { "y" } else { "ies" }
        ),
        session_id: None,
        queue_entry_id: None,
        evidence: over
            .iter()
            .map(|usage| {
                format!(
                    "pool {} archive(s) {}, host state {} archive(s) {}, bound {}",
                    usage.pool.archives,
                    human(usage.pool.bytes),
                    usage.host_state.archives,
                    human(usage.host_state.bytes),
                    human(usage.bound_bytes)
                )
            })
            .chain((!sessions.is_empty()).then(|| {
                format!(
                    "sessions holding unique work: {}",
                    sessions
                        .iter()
                        .map(i64::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }))
            .collect(),
        commands: vec![
            "aethyme storage archives".into(),
            "aethyme storage status --json".into(),
        ],
    })
}

/// How many unlanded recovery archives `storage.over-budget` names one by one.
pub(super) const UNLANDED_ARCHIVE_EXAMPLES: usize = 5;

/// The `storage.over-budget` lines for archives kept because their work is
/// not landed: a few by name and a count. Every such archive used to be its
/// own line, and on a host that kept thousands this one advice entry was most
/// of the full status document. `aethyme storage status --json` lists them all.
pub(in super::super) fn unlanded_archive_evidence(archives: &[String]) -> Vec<String> {
    let mut evidence: Vec<String> = archives
        .iter()
        .take(UNLANDED_ARCHIVE_EXAMPLES)
        .map(|id| format!("recovery archive {id} holds unlanded work and is kept"))
        .collect();
    if archives.len() > UNLANDED_ARCHIVE_EXAMPLES {
        evidence.push(format!(
            "and {} more recovery archive(s) holding unlanded work ({} in all); \
             `aethyme storage status --json` lists every one",
            archives.len() - UNLANDED_ARCHIVE_EXAMPLES,
            archives.len()
        ));
    }
    evidence
}

/// `storage.budget-config-invalid`: `storage.toml` cannot be read, so the
/// worker runs on default budgets (an older binary on the host rejects keys
/// it does not know in the same way).
pub(super) fn budget_config_invalid_advice(error: String) -> crate::StatusAdvice {
    crate::StatusAdvice {
        id: "storage.budget-config-invalid",
        severity: crate::StatusAdviceSeverity::Warning,
        reason: "the host's storage.toml cannot be read; the storage worker runs on default budgets until it is fixed",
        summary: "storage.toml is invalid: default storage budgets in use".into(),
        session_id: None,
        queue_entry_id: None,
        evidence: vec![error],
        commands: vec!["aethyme storage status".into()],
    }
}
