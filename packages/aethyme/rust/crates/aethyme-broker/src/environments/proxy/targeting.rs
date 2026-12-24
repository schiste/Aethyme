//! Waking and choosing the target of a route.

use super::{ProxyConfig, Target, settle, wake_lock};
use crate::environments::routes::{Route, lookup, select_path};
use std::time::Duration;

pub(super) fn ensure_awake(config: &ProxyConfig, route: &Route) -> Result<(), String> {
    let state = if route.state == "active"
        && !super::super::shared::swap_in_progress(&config.root, &route.env_id)
    {
        "active"
    } else {
        settle(config, route).ok_or_else(|| {
            format!(
                "environment {} did not settle within {}s",
                route.env_id, route.wake_timeout_seconds
            )
        })?
    };
    if state == "active" {
        return Ok(());
    }
    if state != "parked" {
        return Err(format!("environment {} is {state}", route.env_id));
    }
    let lock = wake_lock(&route.env_id);
    let _held = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut lifecycle = config.lifecycle()?;
    lifecycle
        .wake(
            &route.env_id,
            Duration::from_secs(route.wake_timeout_seconds),
        )
        .map(|_| ())
        .map_err(|error| format!("{} ({})", error, error.code()))
}

/// The target for `path` on `route`: the longest matching `paths` entry, or
/// the route itself. `Err` names a path target missing from the table.
pub(super) fn target(routes: &[Route], route: &Route, path: &str) -> Result<Target, String> {
    let Some(entry) = select_path(route, path) else {
        return Ok(Target::Route(route.clone()));
    };
    if let Some(url) = &entry.url {
        return Ok(Target::Url(url.clone()));
    }
    let host = entry.host.as_deref().unwrap_or_default();
    lookup(routes, host)
        .cloned()
        .map(Target::Route)
        .ok_or_else(|| {
            format!(
                "path {} of {} routes to {host}, which has no route; is it up?",
                entry.prefix, route.host
            )
        })
}
