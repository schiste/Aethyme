//! The lease listing and its overlaps.

use super::*;

pub(super) fn leases_list(parsed: &Parsed, broker: &mut crate::Broker) -> Result<(), UsageError> {
    let mut overlaps = if parsed.read_only_snapshot {
        broker.lease_overlaps_snapshot()?
    } else {
        broker.refresh_leases()?
    };
    let mut leases = broker.store().active_leases()?;
    if let Some(session) = parsed.session {
        // Keep every overlap involving this session, including its
        // counterpart, while omitting unrelated repository-wide rows.
        broker.store().session(session)?;
        leases.retain(|lease| lease.session_id == session);
        overlaps.retain(|overlap| overlap.session_a == session || overlap.session_b == session);
    }
    let overlap_pairs = broker.overlap_pairs_snapshot(&overlaps);
    print_lease_listing(parsed, leases, overlaps, overlap_pairs)?;
    Ok(())
}

fn print_lease_listing(
    parsed: &Parsed,
    leases: Vec<crate::Lease>,
    overlaps: Vec<crate::Overlap>,
    overlap_pairs: Vec<crate::OverlapPair>,
) -> Result<(), UsageError> {
    if parsed.json {
        let mut result = serde_json::json!({
            "leases": leases,
            "overlaps": overlaps,
            "overlap_pairs": overlap_pairs,
        });
        if let Some(session) = parsed.session {
            result["session_filter"] = serde_json::json!(session);
        }
        out!("{}", serde_json::to_string_pretty(&result)?);
    } else if leases.is_empty() {
        out!("No active leases.");
    } else {
        out!("{:<4} {:<9} {:<21} PATH", "SID", "KIND", "SCOPE");
        for lease in leases {
            out!(
                "{:<4} {:<9} {:<21} {}",
                lease.session_id,
                lease.kind.as_str(),
                match lease.scope() {
                    crate::types::LeaseScope::Exact => "exact",
                    crate::types::LeaseScope::RecursiveDirectory => "recursive directory",
                },
                lease.path
            );
        }
        print_overlap_warnings(&overlap_pairs);
    }
    Ok(())
}
