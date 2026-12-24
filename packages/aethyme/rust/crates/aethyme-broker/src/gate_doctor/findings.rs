//! Building findings for nested verification slots.

use super::*;

pub(super) fn finding(
    id: GateDiagnosticId,
    gate: Option<&str>,
    severity: GateDiagnosticSeverity,
    confidence: GateDiagnosticConfidence,
    summary: impl Into<String>,
    evidence: Vec<String>,
    remediation: impl Into<String>,
) -> GateDiagnostic {
    debug_assert!(!evidence.is_empty());
    GateDiagnostic {
        id,
        gate: gate.map(str::to_string),
        severity,
        confidence,
        summary: summary.into(),
        evidence,
        remediation: remediation.into(),
    }
}

/// Report a verification slot that had to be placed inside the repository.
///
/// The slot is a checkout, and a checkout nested inside the tree under test is
/// not isolated from it: anything walking upward for a workspace root -- the
/// ordinary discovery idiom -- resolves to the *enclosing* checkout whenever
/// the slot is absent or half-built, and answers with the wrong tree instead
/// of failing. Outside the repository the same walk finds nothing and fails
/// loudly, which is the property gate isolation actually depends on (#149).
///
/// Placement is decided at runtime from what the process can write, so only a
/// live inspection can say whether it landed outside. Nothing here is
/// actionable from the gate definitions alone, which is why it is not a static
/// diagnostic.
pub(super) fn nested_verification_slot_finding(
    placement: &crate::verification::SlotPlacement,
) -> Option<GateDiagnostic> {
    if let Some(refusal) = &placement.blocking_refusal {
        return Some(finding(
            GateDiagnosticId::VerificationSlotUnavailable,
            None,
            GateDiagnosticSeverity::Warning,
            GateDiagnosticConfidence::High,
            "verification slot storage is unavailable",
            vec![format!(
                "the explicit verification location {} was refused: {refusal}",
                placement.directory.display()
            )],
            "Restore the configured external worktree location or change its explicit setting; verification will not silently move its slot to another volume.",
        ));
    }
    if !placement.inside_repository {
        return None;
    }
    let mut evidence = vec![format!(
        "placed  {} (fallback)",
        placement.directory.display()
    )];
    if let Some(preferred) = &placement.preferred {
        evidence.push(format!("wanted  {}", preferred.display()));
    }
    evidence.extend(
        placement
            .refusals
            .iter()
            .map(|refusal| format!("because {refusal}")),
    );
    evidence.push(
        "risk    ancestor-walk discovery started below this slot resolves to the enclosing checkout instead of failing"
            .into(),
    );
    Some(finding(
        GateDiagnosticId::NestedVerificationSlot,
        None,
        GateDiagnosticSeverity::Warning,
        GateDiagnosticConfidence::High,
        "verification slot is nested inside the repository",
        evidence,
        "Give the broker a writable directory outside this checkout: set AETHYME_HOST_STATE_DIR, or lift the sandbox restriction confining writes to the checkout.",
    ))
}
