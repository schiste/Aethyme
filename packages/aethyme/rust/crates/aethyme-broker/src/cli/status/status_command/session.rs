//! The one-session view: what `status --session` and a session checkout
//! print.

use super::*;

mod render;

/// Everything the session view prints, read before anything is written.
struct SessionReads {
    block: serde_json::Value,
    scratch_dir: Option<std::path::PathBuf>,
    count: usize,
    records: Vec<serde_json::Value>,
    peers: serde_json::Value,
    coordination: crate::agent_hook::SessionCoordination,
    main_checkout: Option<crate::main_checkout_sync::MainCheckoutStatus>,
    main_checkout_advice: Vec<crate::StatusAdvice>,
    gc_service_advice: Option<crate::StatusAdvice>,
    stack: Option<serde_json::Value>,
}

pub(super) fn run_session_view(
    parsed: &Parsed,
    broker: &mut Broker,
    session_id: i64,
    clock: &StatusClock,
) -> Result<(), UsageError> {
    let form = clock.form;
    let reads = read_session_view(broker, session_id, clock.gc_service_may_repair)?;
    let _render = crate::phase_telemetry::span("status_session_render");
    if parsed.json {
        render::render_session_json(parsed, broker, session_id, form, reads)?;
    } else {
        render::render_session_text(reads);
    }
    record_status_metric(
        parsed,
        form,
        &std::collections::BTreeMap::from([
            ("open".into(), clock.open_ms),
            (
                "command_total".into(),
                clock.opened.elapsed().as_millis() as u64,
            ),
        ]),
        0,
    );
    Ok(())
}

fn read_session_view(
    broker: &mut Broker,
    session_id: i64,
    gc_service_may_repair: bool,
) -> Result<SessionReads, UsageError> {
    let coordination = {
        let _span = crate::phase_telemetry::span("status_session_coordination");
        crate::agent_hook::session_coordination(broker, Some(session_id))
    };
    let mut block = {
        let _span = crate::phase_telemetry::span("status_session_block");
        crate::cli::status_extras::routine_session_block(broker, session_id, &coordination)?
    };
    // Where the session's build output and temporary files belong
    // (read-only: status never creates one).
    let scratch_dir = {
        let _span = crate::phase_telemetry::span("status_session_scratch_dir");
        broker.session_scratch_dir(session_id)
    };
    if let Some(object) = block.as_object_mut() {
        object.insert("scratch_dir".into(), serde_json::json!(scratch_dir));
    }
    let lease_requests = crate::phase_telemetry::span("status_session_lease_requests");
    let requests = broker.session_pending_lease_release_requests(session_id)?;
    let count = requests.len();
    let records: Vec<_> = requests.into_iter().take(10)
            .map(|request| serde_json::json!({
                "request_id": request.request_id, "requester_session_id": request.requester_session_id,
                "holder_session_id": request.holder_session_id, "path": request.path
            })).collect();
    drop(lease_requests);
    let peers = {
        let _span = crate::phase_telemetry::span("status_session_peers");
        crate::agent_hook::session_peer_view(broker, session_id)?
    };
    // The primary checkout's sync state and its advice: the session view
    // is what `status --json` shows from a checkout with a session,
    // including a session adopted on the primary checkout itself.
    let main_checkout_span = crate::phase_telemetry::span("status_main_checkout");
    let main_checkout = crate::main_checkout_sync::load_current_state(
        broker.store_ref(),
        broker.main_root(),
        now_ms(),
    );
    let main_checkout_advice =
        crate::main_checkout_sync::status_advice(broker.store_ref(), broker.main_root(), now_ms());
    drop(main_checkout_span);
    // This repository's scheduled GC service: the session view is the
    // status most agents read, so it notices a stale binding as well.
    let gc_service_advice = broker.gc_service_status_advice(false, gc_service_may_repair);
    // Parent, children, recorded PR states and one next action, when the
    // session is part of a stack.
    let stack = {
        let _span = crate::phase_telemetry::span("status_session_stack");
        broker.session_stack_view(session_id)
    };
    Ok(SessionReads {
        block,
        scratch_dir,
        count,
        records,
        peers,
        coordination,
        main_checkout,
        main_checkout_advice,
        gc_service_advice,
        stack,
    })
}
