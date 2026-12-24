//! Incoming edges and edge totals.

use super::*;

impl GraphStore {
    /// Return middleware/auth/header relations around a route, surface, or
    /// exact file path.
    pub fn middleware_chain_for_route(
        &self,
        route_or_file: &str,
    ) -> Result<FlowChain, GraphStoreError> {
        middleware_chain_for_route_from(&self.db, route_or_file)
    }

    /// Return a bounded forwarding/header chain starting from a surface.
    pub fn forwarding_chain_for_surface(
        &self,
        surface: &str,
    ) -> Result<FlowChain, GraphStoreError> {
        forwarding_chain_for_surface_from(&self.db, surface)
    }
}

impl ReadOnlyGraphStore {
    /// Return middleware/auth/header relations around a route, surface, or
    /// exact file path.
    pub fn middleware_chain_for_route(
        &self,
        route_or_file: &str,
    ) -> Result<FlowChain, GraphStoreError> {
        middleware_chain_for_route_from(&self.db, route_or_file)
    }

    /// Return a bounded forwarding/header chain starting from a surface.
    pub fn forwarding_chain_for_surface(
        &self,
        surface: &str,
    ) -> Result<FlowChain, GraphStoreError> {
        forwarding_chain_for_surface_from(&self.db, surface)
    }
}
