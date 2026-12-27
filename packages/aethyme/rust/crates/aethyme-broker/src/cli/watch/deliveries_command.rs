//! `broker deliveries`.

use super::*;

pub(in super::super) fn run_deliveries(parsed: Parsed) -> Result<(), UsageError> {
    let action = parsed
        .positional
        .first()
        .map(String::as_str)
        .ok_or_else(|| {
            UsageError::Message("deliveries requires subscribe, list, claim, or complete".into())
        })?;
    validate_deliveries_arguments(&parsed, action)?;
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    match action {
        "dispatch" => {
            let adapter = parsed.adapter.as_deref().unwrap_or("chau7");
            let worker = parsed.worker.as_deref().ok_or_else(|| {
                UsageError::Message("deliveries dispatch requires --worker <id>".into())
            })?;
            let seconds = parsed.seconds.unwrap_or(120);
            let claim = broker.claim_next_delivery(adapter, worker, seconds, now_ms())?;
            let claimed = match claim.delivery {
                Some(envelope) => Some(ClaimedDelivery::from_pull_request(envelope)),
                None => broker
                    .claim_next_repository_delivery(adapter, worker, seconds, now_ms())?
                    .map(ClaimedDelivery::from_repository),
            };
            let Some(envelope) = claimed else {
                mark_idle_delivery_poll();
                if parsed.json {
                    out!("{}", serde_json::json!({"claimed": false}));
                } else {
                    out!("no delivery pending for adapter {adapter}");
                }
                return Ok(());
            };
            let session = broker.store().session(envelope.session_id)?;
            let raw = match parsed.tabs_file.as_deref() {
                Some(path) => std::fs::read_to_string(path).map_err(|error| {
                    UsageError::Message(format!("cannot read {}: {error}", path.display()))
                })?,
                None => {
                    use std::io::Read;
                    let mut buffer = String::new();
                    std::io::stdin()
                        .read_to_string(&mut buffer)
                        .map_err(|error| {
                            UsageError::Message(format!("cannot read tabs from stdin: {error}"))
                        })?;
                    buffer
                }
            };
            let tabs: Vec<crate::Chau7Tab> = serde_json::from_str(&raw).map_err(|error| {
                UsageError::Message(format!(
                    "tab snapshot is not a Chau7 tab_list array: {error}"
                ))
            })?;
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
            if let Some(tab) =
                resolved_tab_id.and_then(|tab_id| tabs.iter().find(|tab| tab.tab_id == tab_id))
            {
                broker
                    .store()
                    .update_session_context(session.id, &tab.session_context())?;
            }
            // Deferral and abandonment are terminal for this claim, so the
            // broker completes them. A send stays open: only the caller knows
            // whether the transport actually landed.
            match &action {
                crate::Chau7DispatchAction::Defer { why, .. } => {
                    complete_any_delivery(
                        &mut broker,
                        envelope.id,
                        worker,
                        envelope.generation,
                        crate::DeliveryCompletion::Retry,
                        Some("tab_not_ready"),
                    )?;
                    if !parsed.json {
                        out!("deferred delivery {}: {why}", envelope.id);
                    }
                }
                crate::Chau7DispatchAction::Abandon { why } => {
                    complete_any_delivery(
                        &mut broker,
                        envelope.id,
                        worker,
                        envelope.generation,
                        crate::DeliveryCompletion::Failed,
                        Some("tab_unresolvable"),
                    )?;
                    if !parsed.json {
                        out!("abandoned delivery {}: {why}", envelope.id);
                    }
                }
                crate::Chau7DispatchAction::Send { tab_id, .. } => {
                    if !parsed.json {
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
            if parsed.json {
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
        }
        "resolve-tab" => {
            let session_id = parsed.session.ok_or_else(|| {
                UsageError::Message("deliveries resolve-tab requires --session <id>".into())
            })?;
            let session = broker.store().session(session_id)?;
            let raw = match parsed.tabs_file.as_deref() {
                Some(path) => std::fs::read_to_string(path).map_err(|error| {
                    UsageError::Message(format!("cannot read {}: {error}", path.display()))
                })?,
                None => {
                    use std::io::Read;
                    let mut buffer = String::new();
                    std::io::stdin()
                        .read_to_string(&mut buffer)
                        .map_err(|error| {
                            UsageError::Message(format!("cannot read tabs from stdin: {error}"))
                        })?;
                    buffer
                }
            };
            let tabs: Vec<crate::Chau7Tab> = serde_json::from_str(&raw).map_err(|error| {
                UsageError::Message(format!(
                    "tab snapshot is not a Chau7 tab_list array: {error}"
                ))
            })?;
            let outcome =
                crate::resolve_session_tab(&tabs, &session.worktree_path, &session.branch);
            if let Ok(resolution) = &outcome
                && let Some(tab) = tabs.iter().find(|tab| tab.tab_id == resolution.tab_id)
            {
                broker
                    .store()
                    .update_session_context(session.id, &tab.session_context())?;
            }
            if parsed.json {
                let body = match &outcome {
                    Ok(resolution) => serde_json::json!({"resolved": resolution}),
                    Err(refusal) => serde_json::json!({"refused": refusal}),
                };
                out!("{}", serde_json::to_string_pretty(&body)?);
            } else {
                match &outcome {
                    Ok(resolution) => out!(
                        "session {} -> {} ({:?}{})",
                        session_id,
                        resolution.tab_id,
                        resolution.readiness,
                        if resolution.mcp_controlled {
                            ", mcp-controlled"
                        } else {
                            ""
                        }
                    ),
                    Err(refusal) => out!("refused: {refusal:?}"),
                }
            }
            if outcome.is_err() {
                std::process::exit(2);
            }
        }
        "subscribe" => {
            let adapter = parsed.adapter.as_deref().ok_or_else(|| {
                UsageError::Message("deliveries subscribe requires --adapter <name>".into())
            })?;
            let target = parsed.target.as_deref().ok_or_else(|| {
                UsageError::Message("deliveries subscribe requires --target <opaque-id>".into())
            })?;
            if let Some(repo_watch_id) = parsed.repo_watch_id {
                if parsed.watch_id.is_some() {
                    return Err(UsageError::Message(
                        "deliveries subscribe takes --watch <pr-watch-id> or --repo-watch <repo-watch-id>, not both".into(),
                    ));
                }
                let policy = crate::RepositoryDeliveryPolicy::parse(
                    parsed.policy.as_deref().unwrap_or("review"),
                )
                .map_err(UsageError::Message)?;
                let subscription = broker.subscribe_repository_delivery(
                    repo_watch_id,
                    adapter,
                    target,
                    policy,
                    now_ms(),
                )?;
                if parsed.json {
                    out!("{}", serde_json::to_string_pretty(&subscription)?);
                } else {
                    out!(
                        "Repository delivery subscription {}: repository watch {}, adapter {}, target {}, policy {}.",
                        subscription.id,
                        subscription.repository_watch_id,
                        subscription.adapter,
                        subscription.target,
                        subscription.policy.as_str(),
                    );
                }
                return Ok(());
            }
            let watch_id = parsed.watch_id.ok_or_else(|| {
                UsageError::Message(
                    "deliveries subscribe requires --watch <pr-watch-id> or --repo-watch <repo-watch-id>".into(),
                )
            })?;
            if parsed.policy.as_deref() == Some("review") {
                return Err(UsageError::Message(
                    "--policy review applies to repository watches; use --repo-watch <id>, or review-and-push for a PR watch".into(),
                ));
            }
            let policy = parse_delivery_policy(parsed.policy.as_deref())?;
            let subscription = broker.subscribe_pull_request_delivery(
                watch_id,
                adapter,
                target,
                policy,
                now_ms(),
            )?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&subscription)?);
            } else {
                out!(
                    "Delivery subscription {}: watch {}, adapter {}, target {}, policy {}.",
                    subscription.id,
                    subscription.watch_id,
                    subscription.adapter,
                    subscription.target,
                    subscription.policy.as_str(),
                );
            }
        }
        "list" => {
            let items = broker.delivery_outbox(parsed.adapter.as_deref(), parsed.all)?;
            let repository_items =
                broker.repository_delivery_outbox(parsed.adapter.as_deref(), parsed.all)?;
            if parsed.json {
                // One array: pull-request items carry `batch_id`, repository
                // items carry `source: "repository"` and `event_id`.
                let mut values = Vec::with_capacity(items.len() + repository_items.len());
                for item in &items {
                    values.push(serde_json::to_value(item)?);
                }
                for item in &repository_items {
                    values.push(serde_json::to_value(item)?);
                }
                out!("{}", serde_json::to_string_pretty(&values)?);
            } else if items.is_empty() && repository_items.is_empty() {
                out!("No delivery outbox items.");
            } else {
                for item in items {
                    out!(
                        "Delivery {}: batch {}, subscription {}, {}, generation {}, attempts {}",
                        item.id,
                        item.batch_id,
                        item.subscription_id,
                        item.status.as_str(),
                        item.generation,
                        item.attempt_count,
                    );
                }
                for item in repository_items {
                    out!(
                        "Delivery {}: repository event {}, subscription {}, {}, generation {}, attempts {}",
                        item.id,
                        item.event_id,
                        item.subscription_id,
                        item.status.as_str(),
                        item.generation,
                        item.attempt_count,
                    );
                }
            }
        }
        "claim" => {
            let adapter = parsed.adapter.as_deref().ok_or_else(|| {
                UsageError::Message("deliveries claim requires --adapter <name>".into())
            })?;
            let worker = parsed.worker.as_deref().ok_or_else(|| {
                UsageError::Message("deliveries claim requires --worker <id>".into())
            })?;
            let report = broker.claim_next_delivery(
                adapter,
                worker,
                parsed
                    .seconds
                    .unwrap_or(crate::DEFAULT_DELIVERY_CLAIM_SECONDS),
                now_ms(),
            )?;
            if report.delivery.is_none() {
                let repository = broker.claim_next_repository_delivery(
                    adapter,
                    worker,
                    parsed
                        .seconds
                        .unwrap_or(crate::DEFAULT_DELIVERY_CLAIM_SECONDS),
                    now_ms(),
                )?;
                if let Some(delivery) = repository {
                    if parsed.json {
                        out!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "schema_version": report.schema_version,
                                "claimed": true,
                                "delivery": delivery,
                            }))?
                        );
                    } else {
                        out!(
                            "Claimed delivery {} generation {} for {}. Use --json to read its structured envelope and prompt.",
                            delivery.item.id,
                            delivery.item.generation,
                            delivery.subscription.target,
                        );
                    }
                    return Ok(());
                }
                mark_idle_delivery_poll();
            }
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else if let Some(delivery) = report.delivery {
                out!(
                    "Claimed delivery {} generation {} for {}. Use --json to read its structured envelope and prompt.",
                    delivery.item.id,
                    delivery.item.generation,
                    delivery.subscription.target,
                );
            } else {
                out!("No pending delivery for adapter {adapter}.");
            }
        }
        "complete" => {
            let id = parsed.note_id.ok_or_else(|| {
                UsageError::Message("deliveries complete requires --id <delivery-id>".into())
            })?;
            let worker = parsed.worker.as_deref().ok_or_else(|| {
                UsageError::Message("deliveries complete requires --worker <id>".into())
            })?;
            let generation = parsed.generation.ok_or_else(|| {
                UsageError::Message("deliveries complete requires --generation <n>".into())
            })?;
            let completion = match parsed.outcome.as_deref() {
                Some("delivered") => crate::DeliveryCompletion::Delivered,
                Some("retry") => crate::DeliveryCompletion::Retry,
                Some("failed") => crate::DeliveryCompletion::Failed,
                _ => {
                    return Err(UsageError::Message(
                        "deliveries complete requires --outcome delivered|retry|failed".into(),
                    ));
                }
            };
            if crate::is_repository_delivery_id(id) {
                let item = broker.complete_repository_delivery(
                    id,
                    worker,
                    generation,
                    completion,
                    parsed.error_code.as_deref(),
                    now_ms(),
                )?;
                if parsed.json {
                    out!("{}", serde_json::to_string_pretty(&item)?);
                } else {
                    out!("Delivery {} is {}.", item.id, item.status.as_str());
                }
                return Ok(());
            }
            let item = broker.complete_delivery(
                id,
                worker,
                generation,
                completion,
                parsed.error_code.as_deref(),
                now_ms(),
            )?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&item)?);
            } else {
                out!("Delivery {} is {}.", item.id, item.status.as_str());
            }
        }
        other => {
            return Err(UsageError::Message(format!(
                "unknown deliveries action {other:?} — expected subscribe, list, claim, or complete"
            )));
        }
    }
    Ok(())
}
