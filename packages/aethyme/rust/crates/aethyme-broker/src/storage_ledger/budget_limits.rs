//! The byte limit of a class, the archive floor and a root total.

use super::*;

impl Budgets {
    /// The class budget, if the class has one.
    pub fn class_bytes(&self, class: Class) -> Option<u64> {
        match class {
            Class::RecoveryArchives => Some(self.recovery_archives_bytes),
            Class::SymbolIndex => Some(self.symbol_index_bytes),
            Class::GraphStores => Some(self.graph_stores_bytes),
            Class::MainGraphs => Some(self.main_graphs_bytes),
            Class::QualificationRetained => Some(self.qualification_retained_bytes),
            Class::ToolCaches => Some(self.tool_caches_bytes),
            Class::PreparationCache => Some(self.preparation_cache_bytes),
            _ => None,
        }
    }

    /// The recovery archive floor of a volume of `total_bytes` (`0` when
    /// its size is unknown): the larger of `free_floor_bytes` and
    /// `recovery_archive_free_floor_percent` of it, the share capped at
    /// `recovery_archive_free_floor_cap_bytes`.
    pub fn recovery_archive_floor(&self, total_bytes: u64) -> u64 {
        let share = u128::from(total_bytes)
            * u128::from(self.recovery_archive_free_floor_percent.min(100))
            / 100;
        let share = u64::try_from(share)
            .unwrap_or(u64::MAX)
            .min(self.recovery_archive_free_floor_cap_bytes);
        self.free_floor_bytes.max(share)
    }

    /// The total for one kind of root (worktrees excluded).
    pub fn root_total(&self, kind: RootKind) -> u64 {
        match kind {
            RootKind::HostState => self.host_state_total_bytes,
            RootKind::HostCache => self.host_cache_total_bytes,
            RootKind::WorktreeRoot | RootKind::Storage => self.storage_total_bytes,
        }
    }
}
