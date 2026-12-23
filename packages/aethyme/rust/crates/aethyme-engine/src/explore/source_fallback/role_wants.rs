//! Which path roles a request asks for, shared by scan order and ranking.
use super::{PathRole, QueryTerms};

/// The path roles a request asks about, which rank level with source.
#[derive(Clone, Copy)]
pub(super) struct RoleWants {
    tests: bool,
    docs: bool,
    config: bool,
}

impl RoleWants {
    pub fn of(query: &QueryTerms) -> Self {
        RoleWants {
            tests: query.mentions(&["test", "tests", "testing", "spec", "specs"]),
            docs: query.mentions(&["doc", "docs", "documentation", "readme", "guide"]),
            config: query.mentions(&[
                "config",
                "configuration",
                "configured",
                "configure",
                "setting",
                "settings",
            ]),
        }
    }

    /// Ranking weight of a file with this role.
    pub fn weight(self, role: PathRole, retired: bool) -> f64 {
        role.weight(self.tests, self.docs, self.config) * if retired { 0.6 } else { 1.0 }
    }
}
