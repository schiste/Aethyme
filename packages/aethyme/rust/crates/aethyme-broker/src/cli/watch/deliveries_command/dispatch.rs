//! `deliveries dispatch`: claim one delivery and decide what a tab does with it.

use super::*;

pub(super) fn dispatch(broker: &mut crate::Broker, parsed: &Parsed) -> Result<(), UsageError> {
    let adapter = parsed.adapter.as_deref().unwrap_or("chau7");
    let worker = parsed
        .worker
        .as_deref()
        .ok_or_else(|| UsageError::Message("deliveries dispatch requires --worker <id>".into()))?;
    let seconds = parsed.seconds.unwrap_or(120);
    let Some(envelope) = claim_for_dispatch(broker, adapter, worker, seconds)? else {
        mark_idle_delivery_poll();
        if parsed.json {
            out!("{}", serde_json::json!({"claimed": false}));
        } else {
            out!("no delivery pending for adapter {adapter}");
        }
        return Ok(());
    };
    let session = broker.store().session(envelope.session_id)?;
    let tabs = read_tab_snapshot(parsed.tabs_file.as_deref())?;
    let action = crate::dispatch_action(
        &tabs,
        &session.worktree_path,
        &session.branch,
        &envelope.prompt,
    );
    let resolved_tab_id = match &action {
        crate::Chau7DispatchAction::Send { tab_id, .. }
        | crate::Chau7DispatchAction::Defer { tab_id, .. } => Some(tab_id.as_str()),
        crate::Chau7DispatchAction::Abandon { .. } => None,
    };
    record_tab_context(broker, session.id, &tabs, resolved_tab_id)?;
    settle_dispatch(broker, &envelope, worker, &action, parsed.json)?;
    print_dispatch_report(&envelope, &action, parsed.json)
}

/// The pull-request outbox first, then the repository one.
fn claim_for_dispatch(
    broker: &mut crate::Broker,
    adapter: &str,
    worker: &str,
    seconds: u64,
) -> Result<Option<ClaimedDelivery>, UsageError> {
    let claim = broker.claim_next_delivery(adapter, worker, seconds, now_ms())?;
    Ok(match claim.delivery {
        Some(envelope) => Some(ClaimedDelivery::from_pull_request(envelope)),
        None => broker
            .claim_next_repository_delivery(adapter, worker, seconds, now_ms())?
            .map(ClaimedDelivery::from_repository),
    })
}

fn settle_dispatch(
    broker: &mut crate::Broker,
    envelope: &ClaimedDelivery,
    worker: &str,
    action: &crate::Chau7DispatchAction,
    json: bool,
) -> Result<(), UsageError> {
    // Deferral and abandonment are terminal for this claim, so the
    // broker completes them. A send stays open: only the caller knows
    // whether the transport actually landed.
    match action {
        crate::Chau7DispatchAction::Defer { why, .. } => {
            complete_any_delivery(
                broker,
                envelope.id,
                worker,
                envelope.generation,
                crate::DeliveryCompletion::Retry,
                Some("tab_not_ready"),
            )?;
            if !json {
                out!("deferred delivery {}: {why}", envelope.id);
            }
        }
        crate::Chau7DispatchAction::Abandon { why } => {
            complete_any_delivery(
                broker,
                envelope.id,
                worker,
                envelope.generation,
                crate::DeliveryCompletion::Failed,
                Some("tab_unresolvable"),
            )?;
            if !json {
                out!("abandoned delivery {}: {why}", envelope.id);
            }
        }
        crate::Chau7DispatchAction::Send { tab_id, .. } => {
            if !json {
                out!("send delivery {} to {tab_id}", envelope.id);
                out!(
                    "  complete with: aethyme broker advanced deliveries complete --id {} --worker {} --generation {} --outcome delivered",
                    envelope.id,
                    crate::broker::shell_quote(worker),
                    envelope.generation
                );
            }
        }
    }
    Ok(())
}

fn print_dispatch_report(
    envelope: &ClaimedDelivery,
    action: &crate::Chau7DispatchAction,
    json: bool,
) -> Result<(), UsageError> {
    if json {
        out!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "claimed": true,
                "delivery_id": envelope.id,
                "generation": envelope.generation,
                "session_id": envelope.session_id,
                "source": envelope.source,
                "action": action,
            }))?
        );
    }
    Ok(())
}
