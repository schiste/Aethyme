//! The bounded, redacted lease routing export.

use super::*;

pub(super) fn leases_export(parsed: &Parsed, broker: &mut crate::Broker) -> Result<(), UsageError> {
    let limit = parsed
        .limit
        .map(|value| value as usize)
        .unwrap_or(crate::DEFAULT_LEASE_ROUTING_EXPORT_LIMIT);
    let report = broker.export_lease_routing(
        crate::LeaseRoutingExportOptions {
            session_id: parsed.session,
            queue_entry_id: parsed.entry,
            limit,
        },
        now_ms(),
    )?;
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print_export(&report);
    }
    Ok(())
}

fn print_export(report: &crate::LeaseRoutingExport) {
    out!(
        "Lease routing for {} (session {}, {} of {} rows):",
        report.repository.display_slug,
        report.selector.session_id,
        report.leases.len(),
        report.total_matching
    );
    for lease in &report.leases {
        let routes = if lease.routing_categories.is_empty() {
            "unrouted".into()
        } else {
            lease.routing_categories.join(",")
        };
        out!(
            "  {} [{} / {} / {}] routes={}{}",
            lease.path,
            lease.path_kind.as_str(),
            lease.lease_kind.as_str(),
            lease.state.as_str(),
            routes,
            if lease.conflicting_session_ids.is_empty() {
                String::new()
            } else {
                format!(
                    " conflicts=s{}",
                    lease
                        .conflicting_session_ids
                        .iter()
                        .map(i64::to_string)
                        .collect::<Vec<_>>()
                        .join(",s")
                )
            }
        );
    }
    if report.truncated {
        out!(
            "  truncated: increase --limit up to {}",
            crate::MAX_LEASE_ROUTING_EXPORT_LIMIT
        );
    }
}
