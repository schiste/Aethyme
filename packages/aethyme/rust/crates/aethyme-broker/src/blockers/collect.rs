//! Collecting every blocker.

use super::*;

impl Broker {
    /// Every current blocker for this repository, read-only.
    pub fn blockers(&self) -> BlockerReport {
        self.collect_blockers()
    }

    fn collect_blockers(&self) -> BlockerReport {
        self.collect_blockers_with_recovery(true)
    }

    pub(crate) fn collect_blockers_with_recovery(&self, inspect_recovery: bool) -> BlockerReport {
        let _span = crate::phase_telemetry::span("blockers");
        let mut report = BlockerReport::default();
        let mut linked_host_operations = Vec::new();
        let operations = crate::phase_telemetry::span("blockers_operations");
        match self.operation_blockers(&mut linked_host_operations) {
            Ok(found) => report.blockers.extend(found),
            Err(error) => report
                .unavailable
                .push(source_error("broker.db operations", error)),
        }
        drop(operations);
        let host_operations = crate::phase_telemetry::span("blockers_host_operations");
        match self.host_operation_blockers(&linked_host_operations) {
            Ok(found) => report.blockers.extend(found),
            Err(error) => report
                .unavailable
                .push(source_error("host-operations.db", error)),
        }
        drop(host_operations);
        let resource_leases = crate::phase_telemetry::span("blockers_resource_leases");
        match self.resource_lease_blockers() {
            Ok(found) => report.blockers.extend(found),
            Err(error) => report
                .unavailable
                .push(source_error("host-resources.db", error)),
        }
        drop(resource_leases);
        // Path leases never refuse a claim, so none is a repository-wide
        // blocker; the full lease and liveness views expose them for
        // information.
        if inspect_recovery {
            let _span = crate::phase_telemetry::span("blockers_gate_cache");
            match self.gate_cache_blockers() {
                Ok(found) => report.blockers.extend(found),
                Err(error) => report
                    .unavailable
                    .push(source_error("broker.db gate_results", error)),
            }
        }
        {
            let _span = crate::phase_telemetry::span("blockers_pidfiles");
            report.blockers.extend(self.pidfile_blockers());
        }
        if inspect_recovery {
            let _span = crate::phase_telemetry::span("blockers_action_required");
            match self.action_required_blockers() {
                Ok(found) => report.blockers.extend(found),
                Err(error) => report
                    .unavailable
                    .push(source_error("session worktrees", error)),
            }
        }
        report.paired_recovery = paired_recovery(&report.blockers);
        if report.paired_recovery.is_some() {
            name_the_other_half(&mut report.blockers);
        }
        report
    }
}
