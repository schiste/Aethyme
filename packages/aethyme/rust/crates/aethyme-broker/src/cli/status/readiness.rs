//! `broker readiness` and status advice.

use super::*;

pub(in super::super) fn upstream_relation(local_only: u64, upstream_only: u64) -> String {
    match (local_only, upstream_only) {
        (0, 0) => "fetched upstream matches local main".into(),
        (local, 0) => format!(
            "local main ahead by {local} {}",
            plural(local as usize, "commit", "commits")
        ),
        (0, upstream) => format!(
            "local main behind by {upstream} {}",
            plural(upstream as usize, "commit", "commits")
        ),
        (local, upstream) => format!(
            "diverged: {local} local-only {}, {upstream} upstream-only {}",
            plural(local as usize, "commit", "commits"),
            plural(upstream as usize, "commit", "commits")
        ),
    }
}

pub(in super::super) fn render_readiness_report(
    report: &crate::ReadinessReport,
    json: bool,
) -> Result<(), UsageError> {
    if json {
        out!("{}", crate::render_readiness_json(report)?);
    } else {
        out!("{}", crate::render_readiness_text(report).trim_end());
    }
    Ok(())
}

pub(in super::super) fn render_status_advice(advice: &[crate::StatusAdvice]) {
    out!("Next actions:");
    if advice.is_empty() {
        out!("  none");
        return;
    }
    for (index, item) in advice.iter().enumerate() {
        out!(
            "  {}. {:<7} {}",
            index + 1,
            item.severity.as_str().to_uppercase(),
            item.summary
        );
        if !item.evidence.is_empty() {
            out!("     evidence: {}", item.evidence.join("; "));
        }
        for command in &item.commands {
            out!("     run: {command}");
        }
    }
}

/// `broker readiness`.
pub(in super::super) fn run_readiness(parsed: Parsed) -> Result<(), UsageError> {
    if !parsed.positional.is_empty() {
        return Err(UsageError::Message(
            "readiness does not accept positional arguments".into(),
        ));
    }
    let cwd = std::env::current_dir()
        .map_err(|error| UsageError::Message(format!("cannot resolve cwd: {error}")))?;
    let report = crate::inspect_repository_readiness(&cwd);
    render_readiness_report(&report, parsed.json)?;
    if let Some(required) = parsed.required_mode.as_deref() {
        let required =
            crate::RepositoryOperatingMode::parse_requirement(required).ok_or_else(|| {
                UsageError::Message(
                    "--require must be conflict-only, agent-ready, or parallel-ready".into(),
                )
            })?;
        if !report.meets(required) {
            return Err(UsageError::Exit {
                message: format!(
                    "repository mode {} does not meet required {}",
                    report.operating_mode.as_str(),
                    required.as_str()
                ),
                code: 1,
            });
        }
    }
    Ok(())
}
