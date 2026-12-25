//! Telling which class an entry belongs to, by its known name or pattern.

use super::*;

pub(super) fn all(text: &str, allowed: impl Fn(char) -> bool) -> bool {
    !text.is_empty() && text.chars().all(allowed)
}

/// `<major>.<minor>.<patch>` followed by `-` tokens of `[A-Za-z0-9.]`.
fn versioned_suffix(rest: &str) -> bool {
    let (version, tail) = match rest.split_once('-') {
        Some((version, tail)) => (version, Some(tail)),
        None => (rest, None),
    };
    let parts: Vec<&str> = version.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|part| all(part, |c| c.is_ascii_digit()))
        && tail.is_none_or(|tail| {
            tail.split('-')
                .all(|token| all(token, |c| c.is_ascii_alphanumeric() || c == '.'))
        })
}

/// `aethyme-broker-quick-test-<pid>-<time>-<16 hex>`: the worktree container
/// of a broker quick-test fixture repository.
pub fn is_quick_test_pool(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("aethyme-broker-quick-test-") else {
        return false;
    };
    let parts: Vec<&str> = rest.split('-').collect();
    parts.len() == 3
        && all(parts[0], |c| c.is_ascii_digit())
        && all(parts[1], |c| c.is_ascii_digit())
        && parts[2].len() == 16
        && all(parts[2], |c| matches!(c, '0'..='9' | 'a'..='f'))
}

/// The class of the top-level entry `name` in a root of `kind`.
pub fn classify(kind: RootKind, name: &str) -> Class {
    match kind {
        RootKind::HostState => {
            if let Some(rest) = [
                "rollout-v",
                "rollout-prep-v",
                "rollout-before-files-v",
                "preupgrade-db-backup-v",
            ]
            .iter()
            .find_map(|prefix| name.strip_prefix(prefix))
                && versioned_suffix(rest)
            {
                return Class::RolloutArtifacts;
            }
            if let Some(rest) = ["release-assets-v", "release-recovery-v"]
                .iter()
                .find_map(|prefix| name.strip_prefix(prefix))
                && versioned_suffix(rest)
            {
                return Class::ReleaseArtifacts;
            }
            if let Some(hash) = name.strip_prefix("worktree-roots-")
                && hash.len() == 64
                && all(hash, |c| c.is_ascii_hexdigit())
            {
                return Class::Worktrees;
            }
            match name {
                RELEASE_VERIFICATION_DIRECTORY => Class::ReleaseArtifacts,
                "recovery-archives" => Class::RecoveryArchives,
                "qualification-retained" => Class::QualificationRetained,
                "preparation-cache" => Class::PreparationCache,
                "worktrees" | "worktree-watch-v1" | "worktree-watch-v2" => Class::Worktrees,
                "collaboration"
                | "console-markers"
                | "environments"
                | "environments.db"
                | "gate-trust"
                | "gc-sweep-services"
                | "host-janitor"
                | "host-janitor-service"
                | "janitor.toml"
                | "host-operations.db"
                | "host-resources.db"
                | "operation-locks"
                | "preparation-cache-activity"
                | "preparation-rotation-recovery"
                | "rollout-holds"
                | "run"
                | "watch-services"
                | "mcp"
                | LEDGER_FILE
                | SUMMARY_FILE
                | BUDGET_FILE
                | DIRTY_DIRECTORY
                | CHECKOUTS_DIRECTORY
                | SESSION_SCRATCH_DIRECTORY
                | RECOVERY_ARCHIVE_USAGE_DIRECTORY
                | host_temp::HOST_TEMP_DIRECTORY
                | landing::CACHE_FILE
                | check::LOCK_FILE
                | check::ROOTS_FILE
                | check::GATE_BUDGETS_FILE
                | placement::ARCHIVE_STORAGE_ROOTS_FILE
                | placement::ARCHIVE_STORAGE_ROOTS_LOCK_FILE
                | placement::MIGRATION_STATE_FILE => Class::Coordination,
                _ => Class::Unclassified,
            }
        }
        RootKind::HostCache => match name {
            "gates" => Class::GateCache,
            "symbol-index" => Class::SymbolIndex,
            "graph-stores" => Class::GraphStores,
            "main-graphs" => Class::MainGraphs,
            "cargo"
            | "git-probe"
            | "update-manifests"
            | crate::node_compile_cache::CACHE_DIRECTORY => Class::ToolCaches,
            "worktrees" => Class::Worktrees,
            _ => Class::Unclassified,
        },
        // Repository worktree containers: removed by checkout cleanup only.
        RootKind::WorktreeRoot if is_quick_test_pool(name) => Class::QuickTestPools,
        RootKind::WorktreeRoot => Class::Worktrees,
        RootKind::Storage => {
            if let Some(rest) = name.strip_prefix("release-")
                && let Some((number, tail)) = rest.split_once('-')
                && number.len() == 4
                && all(number, |c| c.is_ascii_digit())
                && all(tail, |c| {
                    c.is_ascii_alphanumeric() || matches!(c, '.' | '-')
                })
            {
                return Class::ReleaseArtifacts;
            }
            match name {
                "build-cache"
                | "private-caches"
                | "private-pnpm-stores"
                | "private-stores"
                | "task-caches" => Class::ToolCaches,
                "qualification-retained" => Class::QualificationRetained,
                "preparation-cache" | "preparation-cache-isolated" => Class::PreparationCache,
                // Placed here by `storage.toml` `[placement]`, in the same
                // layout as in host state and the host cache.
                placement::RECOVERY_ARCHIVE_DIRECTORY => Class::RecoveryArchives,
                placement::GATE_CACHE_DIRECTORY => Class::GateCache,
                "worktrees" | "checkout-preserved" => Class::Worktrees,
                STORAGE_ROOT_MARKER => Class::Coordination,
                _ => Class::Unclassified,
            }
        }
    }
}
