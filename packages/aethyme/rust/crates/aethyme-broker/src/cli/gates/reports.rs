//! Text reports of hooks, the quick test and the verify loop.

use super::*;

pub(in super::super) fn render_hook_reports(
    reports: &[crate::HookReport],
    json: bool,
) -> Result<(), UsageError> {
    if json {
        out!("{}", serde_json::to_string_pretty(reports)?);
    } else {
        for report in reports {
            out!(
                "{:<12} {:<10} {}",
                report.hook,
                report.state.as_str(),
                report.path
            );
        }
    }
    Ok(())
}

pub(in super::super) fn render_quick_test_report(
    report: &crate::QuickTestReport,
    json: bool,
) -> Result<(), UsageError> {
    if json {
        out!("{}", serde_json::to_string_pretty(report)?);
        return Ok(());
    }
    if report.skipped {
        out!("{}", report.message);
        return Ok(());
    }
    out!("{}", report.message);
    if report.chau7.detected {
        out!(
            "Chau7 runtime markers detected: {}",
            report.chau7.markers.join(", ")
        );
    }
    for step in &report.steps {
        out!("{:<8} {:<20} {}", step.status, step.name, step.detail);
    }
    if let Some(gate) = &report.gate_fixture {
        out!("gate fixture: {}", gate.gate_name);
        out!("  passing entry: q{}", gate.passing_entry_id);
        for outcome in &gate.passing_outcomes {
            out!(
                "    {} {}{} (tree {})",
                outcome.gate,
                outcome.status.as_str(),
                if outcome.cached { " (cached)" } else { "" },
                short_commit(&outcome.tree_hash),
            );
        }
        out!(
            "  failing entry: q{} ({})",
            gate.failing_entry_id,
            gate.failing_entry_status.as_str()
        );
        for outcome in &gate.failing_outcomes {
            out!(
                "    {} {}{} (tree {})",
                outcome.gate,
                outcome.status.as_str(),
                if outcome.cached { " (cached)" } else { "" },
                short_commit(&outcome.tree_hash),
            );
        }
    }
    out!(
        "temporary repo removed: {}",
        if report.temp_repo_removed {
            "yes"
        } else {
            "no"
        }
    );
    if let Some(head) = &report.integration_head {
        out!("integration head: {}", &head[..12.min(head.len())]);
    }
    Ok(())
}

pub(in super::super) fn render_verify_loop_report(report: &crate::VerifyLoopReport) {
    out!(
        "Broker verify-loop: {}",
        if report.ok { "passed" } else { "failed" }
    );
    out!(
        "  integration tested: {} @ {}",
        report.integration_branch,
        short_commit(&report.tested_integration_head)
    );
    out!(
        "  integration current: {} @ {}",
        report.integration_branch,
        short_commit(&report.current_integration_head)
    );
    if report.integration_moved {
        out!(
            "  warning: integration moved during verification; tested old tip {}, current tip {}; rerun needed",
            short_commit(&report.tested_integration_head),
            short_commit(&report.current_integration_head)
        );
    }
    out!("Steps:");
    for step in &report.steps {
        out!(
            "  {:<22} {:<5} {} ({}ms)",
            step.name,
            step.status.as_str(),
            step.detail,
            step.duration_ms
        );
    }
    if let Some(quick) = &report.quick_test
        && let Some(head) = &quick.integration_head
    {
        out!("  quick-test temp integration: {}", short_commit(head));
    }
    if let Some(doctor) = &report.doctor {
        out!(
            "  doctor version: {} — {}",
            doctor.version.status.as_str(),
            doctor.version.message
        );
    }
    if report.source_tests.attempted {
        out!(
            "  source test command: {}",
            report.source_tests.command.join(" ")
        );
        if report.source_tests.status != crate::VerifyLoopStepStatus::Pass {
            for line in report
                .source_tests
                .stderr_tail
                .iter()
                .chain(report.source_tests.stdout_tail.iter())
                .take(8)
            {
                out!("    {line}");
            }
        }
    }
    if report.ok {
        out!("Next: none");
    } else if report.integration_moved {
        out!("Next: rerun `aethyme broker advanced verify-loop` on the current integration tip.");
    } else {
        out!("Next: fix the failed step above, then rerun `aethyme broker advanced verify-loop`.");
    }
}
