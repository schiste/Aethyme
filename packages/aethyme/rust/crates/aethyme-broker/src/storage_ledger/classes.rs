//! The classes of storage entries and roots, and what a class allows.

use super::*;

/// What a top-level entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    RecoveryArchives,
    GateCache,
    SymbolIndex,
    GraphStores,
    MainGraphs,
    PreparationCache,
    QualificationRetained,
    ReleaseArtifacts,
    RolloutArtifacts,
    QuickTestPools,
    ToolCaches,
    Worktrees,
    Coordination,
    Unclassified,
}

impl Class {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RecoveryArchives => "recovery_archives",
            Self::GateCache => "gate_cache",
            Self::SymbolIndex => "symbol_index",
            Self::GraphStores => "graph_stores",
            Self::MainGraphs => "main_graphs",
            Self::PreparationCache => "preparation_cache",
            Self::QualificationRetained => "qualification_retained",
            Self::ReleaseArtifacts => "release_artifacts",
            Self::RolloutArtifacts => "rollout_artifacts",
            Self::QuickTestPools => "quick_test_pools",
            Self::ToolCaches => "tool_caches",
            Self::Worktrees => "worktrees",
            Self::Coordination => "coordination",
            Self::Unclassified => "unclassified",
        }
    }
}

/// Which kind of root an entry lives in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RootKind {
    HostState,
    HostCache,
    /// A repository's configured worktree root.
    WorktreeRoot,
    /// A directory an owner adopted (it carries [`STORAGE_ROOT_MARKER`]).
    Storage,
}

/// How a class is kept within its budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    /// Never deleted here, and never walked: owned by another component, or
    /// live state, or not Aethyme's.
    ReportOnly(&'static str),
    /// Children are evicted least recently used first while the class is
    /// over budget, except those used within `idle`; children older than
    /// `expire` go whatever the budget.
    LruChildren {
        idle: Duration,
        expire: Option<Duration>,
    },
    /// Children named for a UTC day (`d<days since the epoch>`, the Node.js
    /// compile cache): a past day's child goes once unchanged for
    /// `past_day_idle`, whatever the budget; today's (or a later day's) is
    /// never removed. Other children are kept as [`Policy::LruChildren`]
    /// with `idle` and `expire`.
    DailyChildren {
        idle: Duration,
        expire: Duration,
        past_day_idle: Duration,
    },
    /// The whole entry goes once nothing in it changed for `age`.
    ExpireEntry { age: Duration },
    /// Over budget, superseded workspace build units are pruned out of each
    /// entry first ([`gate_prune`]); then every entry but the most recently
    /// used one per gate kind goes, then, least recently used first, the
    /// other kinds' entries idle for a day (any idle time under pressure),
    /// never the repository's most recently used entry. An entry with a live
    /// lease is never touched.
    GateCache,
    /// Over budget, oldest first, only archives proven landed and past their
    /// recorded minimum retention; never by age alone.
    RecoveryArchives,
}
