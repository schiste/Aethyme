//! The summary view and the full document.

use super::*;

mod text;

pub(super) fn run_summary(
    parsed: &Parsed,
    broker: &mut Broker,
    clock: &StatusClock,
) -> Result<(), UsageError> {
    let form = clock.form;
    let gc_service_may_repair = clock.gc_service_may_repair;
    let opened = clock.opened;
    let open_ms = clock.open_ms;
    let mut brief = if parsed.read_only_snapshot {
        broker.status_brief_snapshot(now_ms())?
    } else {
        broker.status_brief(now_ms())?
    };
    brief
        .advice
        .extend(broker.gc_service_status_advice(true, gc_service_may_repair));
    brief.advice.extend(broker.pr_watch_service_status_advice());
    brief.phase_timings_ms.insert("open".into(), open_ms);
    brief
        .phase_timings_ms
        .insert("command_total".into(), opened.elapsed().as_millis() as u64);
    let mut evidence_truncated = 0;
    if parsed.json {
        let mut value = serde_json::to_value(&brief)?;
        evidence_truncated = crate::cli::status_extras::cap_document_advice_evidence(&mut value);
        out!("{}", serde_json::to_string_pretty(&value)?);
    } else {
        out!("{}", brief.summary.message);
        render_waiters(&brief.waiters);
        render_status_advice(&brief.advice);
    }
    record_status_metric(parsed, form, &brief.phase_timings_ms, evidence_truncated);
    Ok(())
}

pub(super) fn run_full(
    parsed: &Parsed,
    broker: &mut Broker,
    clock: &StatusClock,
) -> Result<(), UsageError> {
    let form = clock.form;
    let gc_service_may_repair = clock.gc_service_may_repair;
    let opened = clock.opened;
    let open_ms = clock.open_ms;
    let mut status = if parsed.read_only_snapshot {
        let mut status = broker.status_current_snapshot(now_ms())?;
        status
            .advice
            .extend(broker.gc_service_status_advice(true, gc_service_may_repair));
        status
            .advice
            .extend(broker.pr_watch_service_status_advice());
        status
    } else if parsed.refresh {
        broker.status(now_ms())?
    } else {
        broker.status_current(now_ms())?
    };
    status.phase_timings_ms.insert("open".into(), open_ms);
    status
        .phase_timings_ms
        .insert("command_total".into(), opened.elapsed().as_millis() as u64);
    if parsed.json {
        let mut value = serde_json::to_value(&status)?;
        value["form"] = serde_json::json!(StatusForm::Full.as_str());
        let evidence_truncated =
            crate::cli::status_extras::cap_document_advice_evidence(&mut value);
        out!("{}", serde_json::to_string_pretty(&value)?);
        record_status_metric(parsed, form, &status.phase_timings_ms, evidence_truncated);
        return Ok(());
    }
    record_status_metric(parsed, form, &status.phase_timings_ms, 0);
    text::print_full_text(&status);
    Ok(())
}
