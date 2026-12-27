//! The ordinary ways of opening a broker.

use super::*;

impl Broker {
    pub fn open(path_inside_repo: &Path) -> Result<Self, BrokerOpError> {
        let _span = crate::phase_telemetry::span("broker_open");
        Self::open_with_options(path_inside_repo, BrokerOpenOptions::default())
    }

    /// Open a broker with storage locations captured before startup maintenance.
    ///
    /// The returned handle and its recovery, worktree, preparation-cache, and
    /// gate-cache operations use the same host paths.
    pub fn open_with_options(
        path_inside_repo: &Path,
        options: BrokerOpenOptions,
    ) -> Result<Self, BrokerOpError> {
        Self::open_with_graph_impact_provider_and_options(
            path_inside_repo,
            GraphStoreImpactProvider,
            options,
        )
    }

    /// Open a broker with an alternate read-only graph-impact provider.
    /// Provider outcomes remain confined to [`Self::semantic_gate_advice`].
    pub fn open_with_graph_impact_provider(
        path_inside_repo: &Path,
        graph_impact_provider: impl GraphImpactProvider + 'static,
    ) -> Result<Self, BrokerOpError> {
        Self::open_with_graph_impact_provider_and_options(
            path_inside_repo,
            graph_impact_provider,
            BrokerOpenOptions::default(),
        )
    }

    /// Open a broker with an alternate read-only graph-impact provider and
    /// explicit host storage locations captured before startup maintenance.
    pub fn open_with_graph_impact_provider_and_options(
        path_inside_repo: &Path,
        graph_impact_provider: impl GraphImpactProvider + 'static,
        options: BrokerOpenOptions,
    ) -> Result<Self, BrokerOpError> {
        Self::open_with_graph_impact_provider_and_options_for_gc_maintenance(
            path_inside_repo,
            graph_impact_provider,
            options,
            StartupGcMaintenance::Full,
        )
    }
}
