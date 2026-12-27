//! What a query answers, and the order its entries are listed in.

use serde::{Deserialize, Serialize};

/// What `graph related` answers for one path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Related {
    pub path: String,
    /// False when the path is not in the map (new since the map, or not tracked).
    pub known: bool,
    pub language: Option<String>,
    /// Nearest first, at most [`MAX_RELATED_PER_LIST`].
    pub importers: Vec<RelatedHit>,
    /// Nearest first, at most [`MAX_RELATED_PER_LIST`].
    pub tests: Vec<RelatedHit>,
    pub docs: Vec<RelatedHit>,
    /// Before the cap: how many importers, tests and docs there are.
    #[serde(default)]
    pub importers_total: usize,
    #[serde(default)]
    pub tests_total: usize,
    #[serde(default)]
    pub docs_total: usize,
    /// True when any list above was cut at [`MAX_RELATED_PER_LIST`].
    #[serde(default)]
    pub truncated: bool,
    /// Set when this file configures a whole directory of tests or builds, so
    /// a change to it may affect everything under `scope`. The tests are not
    /// listed: `tests_in_scope` counts them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_wide: Option<ScopeWide>,
}

/// Import distance of a [`RelatedHit::reason`]: smaller is nearer.
pub fn reason_rank(reason: &str) -> u8 {
    match reason {
        "direct" => 0,
        "data" => 1,
        "mock" => 2,
        "sibling" => 3,
        "barrel" => 4,
        "two_hop" => 5,
        _ => 6,
    }
}

/// Most entries of one list (importers, tests, docs) an answer carries.
pub const MAX_RELATED_PER_LIST: usize = 1000;

/// A file whose change can reach everything under a directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopeWide {
    /// The configuration file.
    pub file: String,
    /// The directory it governs; `.` for the repository root.
    pub scope: String,
    /// `package_manifest`, `lockfile`, `ts_config`, `build_or_test_config`,
    /// `python_test_config` or `python_dependencies`.
    pub kind: String,
    /// `javascript` or `python`: the language of the tests it governs.
    pub ecosystem: String,
    /// Test files of that language under `scope`, in the map.
    pub tests_in_scope: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelatedHit {
    pub path: String,
    /// Why it is listed: `direct`, `barrel`, `sibling`, `two_hop`, `transitive`, `mock`,
    /// `doc_link`.
    pub reason: String,
    /// For a barrel-transparent hit, the barrel it came through.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    /// How the file was reached: `import` (an import-only path: imports,
    /// mocks, re-exports, naming siblings), `data` (it reads the queried data
    /// file itself) or `data_2hop` (it reaches a data-reading file by
    /// imports). A file reachable both ways is `import`. Docs are `import`.
    #[serde(default = "reached_import")]
    pub reached: String,
}

fn reached_import() -> String {
    "import".into()
}

/// Tier of a [`RelatedHit::reached`]: smaller is listed first.
pub fn reached_rank(reached: &str) -> u8 {
    match reached {
        "import" => 0,
        "data" => 1,
        _ => 2,
    }
}
