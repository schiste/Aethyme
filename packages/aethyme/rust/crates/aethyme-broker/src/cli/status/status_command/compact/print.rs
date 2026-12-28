//! The two ways the compact view is printed.

use super::*;

pub(super) fn print_compact_json(
    parsed: &Parsed,
    broker: &Broker,
    compact: &crate::cli::status_compact::CompactStatus,
    write_lock: Option<&crate::db_busy::LongHeldWriteLock>,
) -> Result<(), UsageError> {
    let _render = crate::phase_telemetry::span("status_compact_render");
    let value = serde_json::to_value(compact)?;
    let mut value = {
        let _span = crate::phase_telemetry::span("status_revision_render");
        crate::cli::status_revision::render(
            value,
            broker.main_root(),
            None,
            parsed.status_revision.as_deref(),
        )?
    };
    value["form"] = serde_json::json!(StatusForm::Compact.as_str());
    value["hint"] = serde_json::json!(crate::cli::status_extras::COMPACT_HINT);
    let stacks = {
        let _span = crate::phase_telemetry::span("status_repository_stack_view");
        broker.repository_stack_view()
    };
    if let Some(stacks) = stacks {
        value["session_stacks"] = stacks;
    }
    let cleanup_advice = {
        let _span = crate::phase_telemetry::span("status_branch_cleanup_advice");
        broker.remote_branch_cleanup_advice()
    };
    if let Some(advice) = cleanup_advice {
        value["remote_branch_cleanup"] = advice;
    }
    if let Some(lock) = write_lock {
        value["database_write_lock"] = serde_json::to_value(lock)?;
    }
    out!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}

pub(super) fn print_compact_text(
    broker: &Broker,
    compact: &crate::cli::status_compact::CompactStatus,
    write_lock: Option<&crate::db_busy::LongHeldWriteLock>,
) {
    let _render = crate::phase_telemetry::span("status_compact_render");
    out!("{}", compact.render_text().trim_end());
    if let Some(lock) = write_lock {
        out!("{}", lock.message);
    }
    let stacks = {
        let _span = crate::phase_telemetry::span("status_repository_stack_view");
        broker.repository_stack_view()
    };
    if let Some(stacks) = stacks {
        out!(
            "Stacks: {} stacked session(s), {} needing attention.",
            stacks["count"],
            stacks["needs_attention"]
        );
    }
    let cleanup_advice = {
        let _span = crate::phase_telemetry::span("status_branch_cleanup_advice");
        broker.remote_branch_cleanup_advice()
    };
    if let Some(advice) = cleanup_advice {
        out!(
            "Remote branches: {} merged-session branch(es) await cleanup; {}",
            advice["backlog"],
            advice["next_action"].as_str().unwrap_or_default()
        );
    }
}
