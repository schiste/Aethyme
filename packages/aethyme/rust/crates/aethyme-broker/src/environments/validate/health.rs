//! Checks on health probes.

use super::Collector;
use crate::environments::spec::{ComponentSpec, HealthSpec};

pub(super) fn validate_health(
    c: &mut Collector<'_>,
    p: Option<&str>,
    n: Option<&str>,
    component: &ComponentSpec,
    health: &HealthSpec,
) {
    let kinds = usize::from(health.http.is_some())
        + usize::from(health.tcp == Some(true))
        + usize::from(health.command.is_some());
    if kinds != 1 {
        c.push(
            "invalid_health",
            p,
            n,
            Some("health"),
            "health needs exactly one of http, tcp = true, command",
            "keep exactly one probe kind",
        );
    }
    if (health.http.is_some() || health.tcp == Some(true)) && !component.listen {
        c.push(
            "health_without_port",
            p,
            n,
            Some("health"),
            "http and tcp probes need the component to listen",
            "set listen = true or use a command probe",
        );
    }
    if let Some(path) = &health.http
        && !path.starts_with('/')
    {
        c.push(
            "invalid_health",
            p,
            n,
            Some("health.http"),
            "http is a path on the component's own port",
            "use a path such as \"/healthz\"",
        );
    }
    if health.timeout_seconds == 0 || health.timeout_seconds > 3600 {
        c.push(
            "invalid_health",
            p,
            n,
            Some("health.timeout_seconds"),
            "timeout_seconds must be 1..=3600",
            "set a timeout in that range",
        );
    }
    if !(50..=60_000).contains(&health.interval_ms) {
        c.push(
            "invalid_health",
            p,
            n,
            Some("health.interval_ms"),
            "interval_ms must be 50..=60000",
            "set an interval in that range",
        );
    }
}
