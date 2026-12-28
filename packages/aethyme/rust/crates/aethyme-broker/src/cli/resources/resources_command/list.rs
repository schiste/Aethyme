//! Listing leases and the requests waiting behind them.

use super::*;

pub(super) fn resources_list(parsed: &Parsed) -> Result<(), UsageError> {
    let coordinator = crate::HostResourceCoordinator::open_read_only_default()?;
    let leases = coordinator.list(parsed.all)?;
    if parsed.json {
        // The documented JSON shape is a lease array; the queue is
        // reported per request by `explain --json`.
        out!("{}", serde_json::to_string_pretty(&leases)?);
    } else {
        if leases.is_empty() {
            out!("No active or quarantined host resource leases.");
        } else {
            for lease in &leases {
                render_host_lease(lease);
            }
        }
        print_waiting_requests(&coordinator)?;
    }
    Ok(())
}

fn print_waiting_requests(coordinator: &crate::HostResourceCoordinator) -> Result<(), UsageError> {
    let waiting = coordinator.waiting()?;
    if !waiting.is_empty() {
        out!("Waiting requests (arrival order):");
        for waiter in &waiting {
            let demands = waiter_demands(waiter);
            out!(
                "  {} position {} — waited {}ms, skipped {} time(s), pid {}: {}",
                waiter.request_id,
                waiter.position,
                waiter.waited_ms,
                waiter.times_skipped,
                waiter
                    .waiter_pid
                    .map_or_else(|| "-".into(), |pid| pid.to_string()),
                demands
            );
        }
    }
    Ok(())
}

fn waiter_demands(waiter: &crate::HostResourceWaiter) -> String {
    waiter
        .demands
        .iter()
        .map(|demand| {
            let reserved = if demand.reserved { " (reserved)" } else { "" };
            match demand.units {
                Some(units) => format!(
                    "{} {}:{}/{}{reserved}",
                    demand.kind,
                    demand.resource,
                    units,
                    demand.limit.unwrap_or(0)
                ),
                None => {
                    format!("{} {}{reserved}", demand.kind, demand.resource)
                }
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}
