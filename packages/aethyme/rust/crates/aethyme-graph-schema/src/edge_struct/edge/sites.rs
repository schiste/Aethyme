//! Call and use sites.

use super::Edge;
use crate::edge_struct::EdgeSite;

impl Edge {
    /// Builder: add a call/use site to the edge.
    pub fn with_site(mut self, site: EdgeSite) -> Self {
        self.sites.push(site);
        self
    }

    /// Builder: replace all sites at once.
    pub fn with_sites(mut self, sites: Vec<EdgeSite>) -> Self {
        self.sites = sites;
        self
    }

    pub fn sites(&self) -> &[EdgeSite] {
        &self.sites
    }
}
