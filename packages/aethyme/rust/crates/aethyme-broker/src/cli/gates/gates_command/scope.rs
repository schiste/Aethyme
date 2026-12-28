//! Which gates two commits select.

use super::*;

pub(super) fn gates_scope(parsed: &Parsed) -> Result<(), UsageError> {
    let base = parsed.base.as_deref().ok_or(UsageError::Message(
        "gates scope requires --base <ref> and --head <ref>".into(),
    ))?;
    let head = parsed.head.as_deref().ok_or(UsageError::Message(
        "gates scope requires --base <ref> and --head <ref>".into(),
    ))?;
    let cwd = std::env::current_dir()
        .map_err(|err| UsageError::Message(format!("cannot resolve cwd: {err}")))?;
    let checkout = crate::GitRepo::discover(&cwd)?;
    let (head_sha, gates) = crate::load_gates_at_commit(&checkout, head)?;
    let graph_policy = crate::graph_integrity::load_graph_policy_at_commit(&checkout, &head_sha)?;
    let report =
        crate::evaluate_gate_scope_with_graph(&checkout, &gates, &graph_policy, base, head)?;
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print_scope(report);
    }
    Ok(())
}

fn print_scope(report: crate::GateScopeEvaluation) {
    out!(
        "Gate scope {}..{} (manifest {})",
        &report.base_sha[..12],
        &report.head_sha[..12],
        &report.manifest_sha256[..12]
    );
    out!("  changed paths: {}", report.changed_paths.len());
    out!(
        "  graph integrity: {} (policy {})",
        if report.graph_integrity.enforced {
            "enforced"
        } else {
            "disabled"
        },
        short_commit(&report.graph_integrity.policy_sha256)
    );
    if report.selected_gates.is_empty() {
        out!("  selected gates: none");
    } else {
        out!("  selected gates:");
        for selection in report.selected_gates {
            match selection.triggered_by {
                Some(path) => out!("    {} ({path})", selection.gate),
                None => out!("    {} (always)", selection.gate),
            }
        }
    }
    out!("  semantic suggestions: advisory, not included");
}
