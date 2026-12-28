//! `deliveries subscribe`, to a repository watch or a pull request watch.

use super::*;

pub(super) fn subscribe(broker: &mut crate::Broker, parsed: &Parsed) -> Result<(), UsageError> {
    let adapter = parsed.adapter.as_deref().ok_or_else(|| {
        UsageError::Message("deliveries subscribe requires --adapter <name>".into())
    })?;
    let target = parsed.target.as_deref().ok_or_else(|| {
        UsageError::Message("deliveries subscribe requires --target <opaque-id>".into())
    })?;
    if let Some(repo_watch_id) = parsed.repo_watch_id {
        return subscribe_repository(broker, parsed, repo_watch_id, adapter, target);
    }
    subscribe_pull_request(broker, parsed, adapter, target)
}

fn subscribe_repository(
    broker: &mut crate::Broker,
    parsed: &Parsed,
    repo_watch_id: i64,
    adapter: &str,
    target: &str,
) -> Result<(), UsageError> {
    if parsed.watch_id.is_some() {
        return Err(UsageError::Message(
            "deliveries subscribe takes --watch <pr-watch-id> or --repo-watch <repo-watch-id>, not both".into(),
        ));
    }
    let policy =
        crate::RepositoryDeliveryPolicy::parse(parsed.policy.as_deref().unwrap_or("review"))
            .map_err(UsageError::Message)?;
    let subscription =
        broker.subscribe_repository_delivery(repo_watch_id, adapter, target, policy, now_ms())?;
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
    Ok(())
}

fn subscribe_pull_request(
    broker: &mut crate::Broker,
    parsed: &Parsed,
    adapter: &str,
    target: &str,
) -> Result<(), UsageError> {
    let watch_id = parsed.watch_id.ok_or_else(|| {
        UsageError::Message(
            "deliveries subscribe requires --watch <pr-watch-id> or --repo-watch <repo-watch-id>"
                .into(),
        )
    })?;
    if parsed.policy.as_deref() == Some("review") {
        return Err(UsageError::Message(
            "--policy review applies to repository watches; use --repo-watch <id>, or review-and-push for a PR watch".into(),
        ));
    }
    let policy = parse_delivery_policy(parsed.policy.as_deref())?;
    let subscription =
        broker.subscribe_pull_request_delivery(watch_id, adapter, target, policy, now_ms())?;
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
    Ok(())
}
