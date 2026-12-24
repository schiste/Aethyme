//! The report as text and JSON.

use super::*;

/// Render the stable, agent-facing readiness summary shared by the standalone
/// inspector and setup commands. Detailed evidence remains available in JSON.
pub fn render_readiness_text(report: &ReadinessReport) -> String {
    let mut lines = vec![format!(
        "Operating mode: {}",
        report.operating_mode.as_str()
    )];
    for id in [
        ReadinessDimensionId::Coordination,
        ReadinessDimensionId::AgentContext,
        ReadinessDimensionId::Validation,
        ReadinessDimensionId::ParallelExecution,
    ] {
        if let Some(dimension) = report
            .dimensions
            .iter()
            .find(|dimension| dimension.id == id)
        {
            lines.push(format!(
                "{}: {}",
                id.human_label(),
                dimension.state.human_label()
            ));
        }
    }

    if let Some(graph) = report
        .dimensions
        .iter()
        .find(|dimension| dimension.id == ReadinessDimensionId::GraphAvailability)
    {
        if graph.state == ReadinessState::NotApplicable {
            lines.push("Graph: disabled by repository policy; no action required.".into());
        } else {
            lines.push(format!(
                "Graph: {} — {}",
                graph.state.human_label(),
                graph.summary
            ));
        }
    }

    let mandatory = [
        ReadinessDimensionId::Coordination,
        ReadinessDimensionId::AgentContext,
        ReadinessDimensionId::Validation,
        ReadinessDimensionId::ParallelExecution,
    ];
    if mandatory.iter().all(|id| {
        report
            .dimensions
            .iter()
            .find(|dimension| dimension.id == *id)
            .is_some_and(|dimension| dimension.state == ReadinessState::Ready)
    }) {
        lines.push(String::new());
        lines.push("All mandatory agent-readiness dimensions are ready.".into());
    }

    let mut actions = Vec::<String>::new();
    for dimension in &report.dimensions {
        if matches!(
            dimension.state,
            ReadinessState::Ready | ReadinessState::NotApplicable
        ) {
            continue;
        }
        for remediation in &dimension.remediation {
            let rendered = match &remediation.command {
                Some(command) => format!("{}: `{command}`", remediation.summary),
                None => remediation.summary.clone(),
            };
            if !actions.contains(&rendered) {
                actions.push(rendered);
            }
        }
    }
    if !actions.is_empty() {
        lines.push(String::new());
        lines.push("Next actions:".into());
        lines.extend(actions.into_iter().map(|action| format!("- {action}")));
    }
    if !report.maintainer_advisories.is_empty() {
        lines.push(String::new());
        lines.push(format!(
            "Maintainer recommendations: {} (advisory only)",
            report.maintainer_advisories.len()
        ));
        for recommendation in &report.maintainer_advisories {
            lines.push(format!(
                "- {:?}: {}",
                recommendation.kind, recommendation.remediation
            ));
        }
    }
    lines.push(String::new());
    lines.join("\n")
}

pub fn render_readiness_json(report: &ReadinessReport) -> Result<String, serde_json::Error> {
    serde_json::to_string_pretty(report)
}
