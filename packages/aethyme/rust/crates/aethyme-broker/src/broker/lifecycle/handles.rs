//! Repository handles and small repository-wide reads.

use super::*;

impl Broker {
    /// Build a bounded, allowlist-only lease routing snapshot without
    /// refreshing leases, events, sessions, or command telemetry.
    pub fn export_lease_routing(
        &self,
        options: crate::LeaseRoutingExportOptions,
        source_time: i64,
    ) -> Result<crate::LeaseRoutingExport, crate::LeaseRoutingExportError> {
        crate::lease_export::build_lease_routing_export(
            &self.repo,
            &self.store,
            options,
            source_time,
        )
    }

    pub(crate) fn main_root_path(&self) -> PathBuf {
        self.main_root.clone()
    }

    pub(crate) fn repo_handle(&self) -> &GitRepo {
        &self.repo
    }

    pub fn pr_check(
        &mut self,
        options: crate::PrCheckOptions,
    ) -> Result<crate::PrCheckReport, BrokerOpError> {
        crate::pr::check_pr_followup(self, options)
    }
}
