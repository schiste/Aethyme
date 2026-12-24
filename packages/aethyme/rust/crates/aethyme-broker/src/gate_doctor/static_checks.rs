//! The static diagnostics of the gates.

use super::*;

/// Inspect only gate definitions. Repository-path coverage is added by the
/// exact-HEAD inspector so this function stays deterministic and easy to use
/// for drafts and in-memory policies.
pub fn static_gate_diagnostics(gates: &[Gate]) -> Vec<GateDiagnostic> {
    let mut findings = Vec::new();

    if !gates.iter().any(|gate| gate.cost <= 1) {
        findings.push(finding(
            GateDiagnosticId::NoCheapGate,
            None,
            GateDiagnosticSeverity::Warning,
            GateDiagnosticConfidence::High,
            "no cheap gate is configured",
            vec![format!(
                "all {} configured gate(s) have cost greater than 1",
                gates.len()
            )],
            "Add a fast cost 0 or 1 gate that gives agents early feedback.",
        ));
    }
    if !gates.iter().any(is_repository_wide) {
        findings.push(finding(
            GateDiagnosticId::NoFullGate,
            None,
            GateDiagnosticSeverity::Warning,
            GateDiagnosticConfidence::High,
            "no repository-wide gate is configured",
            vec!["no gate has empty triggers or a repository-wide glob".into()],
            "Add an explicit full gate for CI and reviewed pre-push validation.",
        ));
    }

    for gate in gates {
        let lower = gate.command.to_ascii_lowercase();
        if gate.timeout_seconds.is_none() {
            findings.push(finding(
                GateDiagnosticId::MissingTimeout,
                Some(&gate.name),
                GateDiagnosticSeverity::Warning,
                GateDiagnosticConfidence::High,
                format!("gate {:?} has no explicit execution timeout", gate.name),
                vec!["timeout_seconds is absent; execution remains unbounded".into()],
                "Set a reviewed positive timeout_seconds value.",
            ));
        }
        if command_needs_isolation(&lower) && gate.resources.is_empty() {
            findings.push(finding(
                GateDiagnosticId::MissingResourceIsolation,
                Some(&gate.name),
                GateDiagnosticSeverity::Warning,
                GateDiagnosticConfidence::Medium,
                format!(
                    "gate {:?} appears to use a shared service without declared broker resources",
                    gate.name
                ),
                vec![format!(
                    "command family {} was detected and resources is empty",
                    service_family(&lower)
                )],
                "Declare the required tcp_port, exclusive_key, or capacity resources and consume the broker-provided environment.",
            ));
        }
        if fixed_resource_identifier(&gate.command) {
            findings.push(finding(
                GateDiagnosticId::FixedResourceIdentifier,
                Some(&gate.name),
                GateDiagnosticSeverity::Warning,
                GateDiagnosticConfidence::Medium,
                format!("gate {:?} appears to use a fixed shared identifier", gate.name),
                vec!["a literal database port, database name, or Docker project assignment was detected without an Aethyme worker/resource variable".into()],
                "Use the environment returned by the declared broker resource lease or AETHYME_GATE_WORKER_ID/AETHYME_TEST_DB_SUFFIX.",
            ));
        }
        if gate.managed_cache.is_none() && shared_writable_cache(&lower) {
            findings.push(finding(
                GateDiagnosticId::SharedWritableCache,
                Some(&gate.name),
                GateDiagnosticSeverity::Warning,
                GateDiagnosticConfidence::Medium,
                format!("gate {:?} names a shared writable cache", gate.name),
                vec!["an explicit writable cache directory is present but managed_cache is absent".into()],
                "Declare managed_cache and route writes through AETHYME_GATE_CACHE_DIR, or make the cache worktree-local.",
            ));
        }
        if tied_to_main(&lower) {
            findings.push(finding(
                GateDiagnosticId::MainCheckoutAssumption,
                Some(&gate.name),
                GateDiagnosticSeverity::Warning,
                GateDiagnosticConfidence::High,
                format!("gate {:?} appears tied to the main branch", gate.name),
                vec!["the command names a main checkout, origin/main, or refs/heads/main".into()],
                "Make the command operate on its current worktree and exact checked-out HEAD.",
            ));
        }
        if masks_exit_status(&lower) {
            findings.push(finding(
                GateDiagnosticId::InconsistentFailureClassification,
                Some(&gate.name),
                GateDiagnosticSeverity::Warning,
                GateDiagnosticConfidence::High,
                format!("gate {:?} can mask a failing command", gate.name),
                vec!["the command contains an unconditional success or disables shell error propagation".into()],
                "Preserve the validation command's nonzero exit status so the broker can classify it.",
            ));
        } else if contains_pipeline(&lower) && !lower.contains("pipefail") {
            findings.push(finding(
                GateDiagnosticId::MissingFailureClassificationEvidence,
                Some(&gate.name),
                GateDiagnosticSeverity::Notice,
                GateDiagnosticConfidence::Medium,
                format!(
                    "gate {:?} uses a pipeline without pipefail evidence",
                    gate.name
                ),
                vec!["a shell pipeline is present and no pipefail contract is visible".into()],
                "Use a wrapper that preserves every failing stage's exit status.",
            ));
        }
    }

    let mut equivalent: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for gate in gates {
        equivalent
            .entry(equivalence_key(gate))
            .or_default()
            .push(gate.name.clone());
    }
    for names in equivalent.values_mut() {
        names.sort();
        if names.len() > 1 {
            findings.push(finding(
                GateDiagnosticId::DuplicateGate,
                None,
                GateDiagnosticSeverity::Notice,
                GateDiagnosticConfidence::High,
                "multiple gates have equivalent commands and triggers",
                vec![format!("equivalent gates: {}", names.join(", "))],
                "Keep one gate or make the distinct validation responsibility explicit.",
            ));
        }
    }

    sort_findings(&mut findings);
    findings
}
