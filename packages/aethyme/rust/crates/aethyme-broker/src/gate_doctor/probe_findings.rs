//! Findings from a probe's mutations and the parsed gates.

use super::*;

pub(super) fn add_probe_mutation_findings(
    findings: &mut Vec<GateDiagnostic>,
    mutations: &GateProbeMutations,
) {
    for (id, paths, summary, remediation) in [
        (
            GateDiagnosticId::ProbeMutatesTracked,
            &mutations.tracked,
            "probe gates modified tracked files",
            "Make gate commands read-only with respect to tracked repository files.",
        ),
        (
            GateDiagnosticId::ProbeCreatesUntracked,
            &mutations.untracked,
            "probe gates created untracked files",
            "Write disposable outputs under ignored, worktree-local paths or broker-managed caches.",
        ),
        (
            GateDiagnosticId::ProbeCreatesIgnored,
            &mutations.ignored,
            "probe gates created ignored files",
            "Confirm ignored outputs are worktree-local and cannot collide across concurrent workers.",
        ),
    ] {
        if !paths.is_empty() {
            findings.push(finding(
                id,
                None,
                GateDiagnosticSeverity::Warning,
                GateDiagnosticConfidence::High,
                summary,
                vec![format!("paths: {}", paths.join(", "))],
                remediation,
            ));
        }
    }
}

pub(super) fn parse_doctor_gates(
    head: &str,
    text: &str,
) -> Result<(Vec<Gate>, Vec<GateDiagnostic>), GateDoctorError> {
    let mut value: toml::Value =
        text.parse()
            .map_err(|error: toml::de::Error| GateDoctorError::InvalidPolicy {
                head: head.into(),
                message: error.to_string(),
            })?;
    let entries = value
        .get_mut("gate")
        .and_then(toml::Value::as_array_mut)
        .ok_or_else(|| GateDoctorError::InvalidPolicy {
            head: head.into(),
            message: "expected at least one [[gate]] table".into(),
        })?;
    let mut findings = Vec::new();
    let mut invalid_names = Vec::new();
    for (index, entry) in entries.iter_mut().enumerate() {
        let Some(table) = entry.as_table_mut() else {
            continue;
        };
        let name = table
            .get("name")
            .and_then(toml::Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("gate[{index}]"));
        let invalid = table
            .get("timeout_seconds")
            .is_some_and(|value| value.as_integer().is_none_or(|seconds| seconds <= 0));
        if invalid {
            table.remove("timeout_seconds");
            invalid_names.push(name.clone());
            findings.push(finding(
                GateDiagnosticId::InvalidTimeout,
                Some(&name),
                GateDiagnosticSeverity::Warning,
                GateDiagnosticConfidence::High,
                format!("gate {name:?} has an invalid execution timeout"),
                vec!["timeout_seconds is not a positive integer".into()],
                "Set timeout_seconds to a reviewed positive integer.",
            ));
        }
    }
    let normalized = toml::to_string(&value).map_err(|error| GateDoctorError::InvalidPolicy {
        head: head.into(),
        message: error.to_string(),
    })?;
    let gates = crate::parse_gates(&normalized)?;
    let mut static_findings = static_gate_diagnostics(&gates);
    static_findings.retain(|finding| {
        finding.id != GateDiagnosticId::MissingTimeout
            || finding
                .gate
                .as_ref()
                .is_none_or(|name| !invalid_names.contains(name))
    });
    findings.extend(static_findings);
    Ok((gates, findings))
}

pub(super) fn trigger_matches(trigger: &str, path: &str) -> bool {
    globset::Glob::new(trigger)
        .ok()
        .map(|glob| glob.compile_matcher().is_match(path))
        .unwrap_or(false)
}
