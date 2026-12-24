//! The gate doctor's progress, report and semantic advice.

use super::*;

pub(in super::super) struct CliGateDoctorProgress;

impl crate::GateProgressSink for CliGateDoctorProgress {
    fn report(&self, line: &str) {
        eprintln!("{line}");
    }
}

pub(in super::super) fn render_gate_doctor(report: &crate::GateDoctorReport) {
    out!(
        "Gate doctor: advisory only at {}",
        short_commit(&report.source_head)
    );
    out!(
        "  repository: {} tracked file(s), {} source file(s)",
        report.tracked_file_count,
        report.source_file_count
    );
    out!("  gates:");
    for gate in &report.gates {
        out!(
            "    [{}] {} — timeout {}; coverage {}% ({}/{} source paths)",
            gate.cost,
            gate.name,
            gate.timeout_seconds
                .map(|seconds| format!("{seconds}s"))
                .unwrap_or_else(|| "unbounded".into()),
            gate.repository_coverage_percent,
            gate.matched_source_paths,
            report.source_file_count,
        );
    }
    if report.findings.is_empty() {
        out!("  findings: none");
    } else {
        out!("  findings:");
        for finding in &report.findings {
            out!(
                "    {:?}/{:?} {:?}{} — {}",
                finding.severity,
                finding.confidence,
                finding.id,
                finding
                    .gate
                    .as_ref()
                    .map(|gate| format!(" [{gate}]"))
                    .unwrap_or_default(),
                finding.summary,
            );
            for evidence in &finding.evidence {
                out!("      evidence: {evidence}");
            }
            out!("      next: {}", finding.remediation);
        }
    }
    if let Some(probe) = &report.probe {
        out!(
            "  probe: {}",
            if probe.passed {
                "passed"
            } else {
                "did not pass"
            }
        );
        out!(
            "    exact HEAD: {}",
            short_commit(&probe.worktree.exact_head)
        );
        out!("    selected: {}", probe.selected_gates.join(", "));
        out!("    normal result cache: untouched");
        for outcome in &probe.outcomes {
            out!(
                "    {}: {}{}",
                outcome.gate,
                gate_status_label(outcome.status, outcome.failure_class),
                outcome
                    .duration_ms
                    .map(|duration| format!(" in {duration}ms"))
                    .unwrap_or_default(),
            );
        }
        for (kind, paths) in [
            ("tracked", &probe.mutations.tracked),
            ("untracked", &probe.mutations.untracked),
            ("ignored", &probe.mutations.ignored),
        ] {
            if !paths.is_empty() {
                out!("    {kind} mutations: {}", capped_join(paths, 8));
            }
        }
    } else {
        out!("  probe: not run (use --probe explicitly)");
    }
}

pub(in super::super) fn render_semantic_gate_advice(report: &crate::SemanticGateAdvice) {
    out!("Semantic gate selection: advisory only");
    out!("  session: {}", report.session_id);
    out!("  enforced by this command: no");
    if report.changed_files.is_empty() {
        out!("  changed files: none");
    } else {
        out!("  changed files: {}", capped_join(&report.changed_files, 8));
    }
    out!(
        "  semantic source: {} ({})",
        report.semantic.provider,
        report.semantic.status.as_str()
    );
    out!("    {}", report.semantic.reason);
    if !report.semantic.impacted_paths.is_empty() {
        out!(
            "  semantic impact paths: {}",
            capped_join(&report.semantic.impacted_paths, 8)
        );
    }
    if report.semantic.truncated {
        out!(
            "  semantic impact result: truncated at {} paths",
            report.semantic.result_limit
        );
    }

    if report.path_selected_gates.is_empty() {
        out!("  path-selected gates: none");
    } else {
        out!("  path-selected gates:");
        for gate in &report.path_selected_gates {
            match &gate.triggered_by {
                Some(path) => out!("    - {} (triggered by {})", gate.gate, path),
                None => out!("    - {} (always runs)", gate.gate),
            }
        }
    }

    if report.semantic_suggested_gates.is_empty() {
        out!("  semantic suggestions: none");
    } else {
        out!("  semantic suggestions:");
        for gate in &report.semantic_suggested_gates {
            match &gate.chain {
                Some(chain) => out!(
                    "    - {} ({} -> {} -> {})",
                    gate.gate,
                    chain.changed_file,
                    chain.caller_file,
                    chain.suggested_gate
                ),
                None => match &gate.triggered_by {
                    Some(path) => out!("    - {} (via {})", gate.gate, path),
                    None => out!("    - {} ({})", gate.gate, gate.reason),
                },
            }
        }
    }
    out!("  next: {}", report.next_action);
}
