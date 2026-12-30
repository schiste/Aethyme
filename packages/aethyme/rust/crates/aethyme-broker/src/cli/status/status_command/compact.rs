//! The compact view, which is the default.

use super::*;

mod print;

/// Takes the broker by value: its release is timed before the command ends.
pub(super) fn run_compact(
    parsed: &Parsed,
    mut broker: Broker,
    clock: &StatusClock,
) -> Result<(), UsageError> {
    let form = clock.form;
    let gc_service_may_repair = clock.gc_service_may_repair;
    let opened = clock.opened;
    let open_ms = clock.open_ms;
    let mut brief = {
        let _span = crate::phase_telemetry::span("status_brief_build");
        if parsed.read_only_snapshot {
            broker.status_brief_snapshot(now_ms())?
        } else {
            broker.status_brief(now_ms())?
        }
    };
    brief
        .advice
        .extend(broker.gc_service_status_advice(true, gc_service_may_repair));
    brief.advice.extend(broker.pr_watch_service_status_advice());
    let context_started = std::time::Instant::now();
    let context = {
        let _span = crate::phase_telemetry::span("status_routine_context");
        broker.routine_status_context(now_ms())?
    };
    let phase_timings_ms = {
        let _span = crate::phase_telemetry::span("status_phase_timing_snapshot");
        brief.phase_timings_ms.insert(
            "context_records".into(),
            context_started.elapsed().as_millis() as u64,
        );
        brief.phase_timings_ms.insert("open".into(), open_ms);
        brief
            .phase_timings_ms
            .insert("command_total".into(), opened.elapsed().as_millis() as u64);
        brief.phase_timings_ms.clone()
    };
    let compact = {
        let _span = crate::phase_telemetry::span("status_compact_projection");
        crate::cli::status_compact::CompactStatus::from_brief(brief, context)
    };
    // Outside the revision: who holds the write lock right now is not a
    // repository change a `--since-revision` reader should see.
    let write_lock = {
        let _span = crate::phase_telemetry::span("status_write_lock_snapshot");
        crate::db_busy::long_held_write_lock(broker.store_ref().db_path())
    };
    if parsed.json {
        print::print_compact_json(parsed, &broker, &compact, write_lock.as_ref())?;
    } else {
        print::print_compact_text(&broker, &compact, write_lock.as_ref());
    }
    {
        let _span = crate::phase_telemetry::span("status_compact_projection_release");
        drop(compact);
    }
    {
        let _span = crate::phase_telemetry::span("status_write_lock_release");
        drop(write_lock);
    }
    {
        let _span = crate::phase_telemetry::span("status_broker_release");
        drop(broker);
    }
    {
        let _span = crate::phase_telemetry::span("status_metric_detail_record");
        record_status_metric(parsed, form, &phase_timings_ms, 0);
    }
    {
        let _span = crate::phase_telemetry::span("status_phase_timing_release");
        drop(phase_timings_ms);
    }
    Ok(())
}
