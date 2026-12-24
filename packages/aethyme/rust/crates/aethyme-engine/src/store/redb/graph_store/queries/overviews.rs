//! Incoming edges and edge totals.

use super::*;

impl GraphStore {
    /// Bounded V2 overview slice over typed nodes plus existing overview data.
    pub fn overview_v2(&self, limits: OverviewV2Limits) -> Result<OverviewV2, GraphStoreError> {
        overview_v2_from(&self.db, limits)
    }

    /// One-shot summary used by the `query-overview` CLI command:
    /// repo metadata + top-N areas at depth 1 + first-N entrypoint files +
    /// top-N risks (by RiskLevel descending).
    pub fn overview(
        &self,
        area_limit: usize,
        entrypoint_limit: usize,
        risk_limit: usize,
    ) -> Result<Overview, GraphStoreError> {
        overview_from(&self.db, area_limit, entrypoint_limit, risk_limit)
    }
}

impl ReadOnlyGraphStore {
    /// Bounded V2 overview slice over typed nodes plus existing overview data.
    pub fn overview_v2(&self, limits: OverviewV2Limits) -> Result<OverviewV2, GraphStoreError> {
        overview_v2_from(&self.db, limits)
    }

    /// One-shot summary for query commands.
    pub fn overview(
        &self,
        area_limit: usize,
        entrypoint_limit: usize,
        risk_limit: usize,
    ) -> Result<Overview, GraphStoreError> {
        overview_from(&self.db, area_limit, entrypoint_limit, risk_limit)
    }
}
