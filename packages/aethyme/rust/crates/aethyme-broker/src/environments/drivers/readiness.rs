//! Waiting for a component to become healthy.

use super::{ComponentIdentity, Driver, DriverContext, Health, probe};
use crate::environments::exec::{DriverError, append_log, log_tail};
use crate::environments::identity::Observation;
use std::time::{Duration, Instant};

/// Poll until healthy, the timeout, or the component disappearing.
pub fn wait_healthy(
    driver: &dyn Driver,
    ctx: &DriverContext<'_>,
    identity: &ComponentIdentity,
) -> Result<(), DriverError> {
    let (timeout, interval) = ctx
        .component
        .health
        .as_ref()
        .map(|h| {
            (
                Duration::from_secs(h.timeout_seconds),
                Duration::from_millis(h.interval_ms),
            )
        })
        .unwrap_or((Duration::from_secs(0), Duration::from_millis(100)));
    let deadline = Instant::now() + timeout;
    loop {
        if driver.observe(ctx, identity) == Observation::Gone {
            return Err(DriverError::StartExited {
                component: ctx.component.name.clone(),
                tail: log_tail(&ctx.log()),
            });
        }
        let last = match probe(ctx) {
            Health::Healthy => return Ok(()),
            Health::NotYet(reason) => reason,
        };
        if Instant::now() >= deadline {
            append_log(&ctx.log(), &format!("[aethyme] health: gave up: {last}\n"));
            return Err(DriverError::Unhealthy {
                component: ctx.component.name.clone(),
                seconds: timeout.as_secs(),
                last,
            });
        }
        std::thread::sleep(interval);
    }
}
