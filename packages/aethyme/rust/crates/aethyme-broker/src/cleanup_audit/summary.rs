//! Totals of an audit.

use super::*;

pub(super) fn summarise(items: &[AuditItem]) -> AuditSummary {
    let mut summary = AuditSummary {
        item_count: items.len(),
        ..AuditSummary::default()
    };
    for disposition in [
        AuditDisposition::Live,
        AuditDisposition::Dirty,
        AuditDisposition::WorktreeOnly,
        AuditDisposition::UnknownProvenance,
        AuditDisposition::RemoteBranchOnly,
        AuditDisposition::IntegrationOnly,
        AuditDisposition::MissingCheckoutMetadata,
        AuditDisposition::InTarget,
    ] {
        summary
            .by_disposition
            .insert(disposition.as_str().to_string(), 0);
    }
    for state in [
        "delivered",
        "integration_only",
        "remote_branch_only",
        "local_only",
        "uncommitted",
        "unknown",
    ] {
        summary.by_work_state.insert(state.to_string(), 0);
    }
    for item in items {
        *summary
            .by_work_state
            .entry(item.work_state.to_string())
            .or_default() += 1;
        *summary
            .by_disposition
            .entry(item.disposition.as_str().to_string())
            .or_default() += 1;
        match item.bytes {
            Some(bytes) => {
                summary.measured_bytes += bytes;
                if item.removable {
                    summary.removable_bytes += bytes;
                }
            }
            None => summary.unmeasured_count += 1,
        }
        if item.removable {
            summary.removable_count += 1;
        }
    }
    summary
}
