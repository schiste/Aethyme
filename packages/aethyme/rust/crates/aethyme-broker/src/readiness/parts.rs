//! The parts a dimension is made of.

use super::*;

pub(super) fn check<'a>(facts: &'a CertificationFacts, id: &str) -> Option<&'a crate::init::Check> {
    facts.checks.iter().find(|check| check.id == id)
}

pub(super) fn evidence(id: impl Into<String>, summary: impl Into<String>) -> ReadinessEvidence {
    ReadinessEvidence {
        id: id.into(),
        summary: summary.into(),
    }
}

pub(super) fn action(summary: impl Into<String>, command: Option<&str>) -> ReadinessAction {
    ReadinessAction {
        summary: summary.into(),
        command: command.map(str::to_owned),
    }
}

pub(super) fn dimension_with(
    id: ReadinessDimensionId,
    state: ReadinessState,
    summary: impl Into<String>,
    evidence: Vec<ReadinessEvidence>,
    remediation: Vec<ReadinessAction>,
) -> ReadinessDimension {
    ReadinessDimension {
        id,
        state,
        summary: summary.into(),
        evidence,
        remediation,
    }
}
