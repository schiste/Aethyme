//! The policy of a class and of one entry.

use super::*;

/// How `class` is enforced.
pub fn policy(class: Class) -> Policy {
    match class {
        Class::RecoveryArchives => Policy::RecoveryArchives,
        Class::GateCache => Policy::GateCache,
        // A symbol-index file is a regenerable cache the engine rewrites
        // whenever it parses; one untouched for a day belongs to a checkout
        // nobody explores any more, so it goes whatever the budget.
        Class::SymbolIndex => Policy::LruChildren {
            idle: HOUR,
            expire: Some(DAY),
        },
        Class::GraphStores => Policy::LruChildren {
            idle: HOUR,
            expire: None,
        },
        // The import/test/doc map of a repository's main branch: tens of
        // megabytes, rebuilt in seconds. A repository nobody has read or
        // built for a day loses it (the 24 h artifact rule); a build prunes
        // older generations on every swap, so none pile up.
        Class::MainGraphs => Policy::LruChildren {
            idle: HOUR,
            expire: Some(DAY),
        },
        Class::QualificationRetained => Policy::LruChildren {
            idle: DAY,
            expire: Some(14 * DAY),
        },
        Class::ToolCaches => Policy::LruChildren {
            idle: 7 * DAY,
            expire: None,
        },
        Class::ReleaseArtifacts | Class::RolloutArtifacts => Policy::ExpireEntry { age: 14 * DAY },
        Class::QuickTestPools => Policy::ExpireEntry { age: DAY },
        Class::PreparationCache => {
            Policy::ReportOnly("rotated by the preparation cache, which knows what is in use")
        }
        Class::Worktrees => Policy::ReportOnly("checkouts are removed by checkout cleanup"),
        Class::Coordination => Policy::ReportOnly("live coordination state"),
        Class::Unclassified => Policy::ReportOnly("not a name Aethyme writes; never deleted"),
    }
}

/// The host-state directory holding a release's throwaway verification
/// checkouts, one directory each.
pub const RELEASE_VERIFICATION_DIRECTORY: &str = "release-verification";

/// How long a verification checkout must be untouched before it goes.
pub const RELEASE_VERIFICATION_EXPIRY: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// How long a daily directory of the Node.js compile cache is kept, used or
/// not: Node.js never prunes it, and a day's directory stops being written
/// once the day is over.
pub const NODE_COMPILE_CACHE_EXPIRY: Duration = Duration::from_secs(14 * 24 * 60 * 60);

/// How long a past day's Node.js compile cache directory must be unchanged
/// before it goes. No new command is pointed at a past day's directory; this
/// covers a process started before midnight that writes its entries when it
/// exits.
pub const NODE_COMPILE_CACHE_PAST_DAY_IDLE: Duration = HOUR;

/// How the top-level entry `name` of `class` is enforced: its class's
/// policy, except that the Node.js compile cache's daily directories go once
/// their day is over (and unchanged for an hour), whatever the tool-cache
/// budget, and today's directory never goes.
pub fn entry_policy(class: Class, name: &str) -> Policy {
    match policy(class) {
        // Throwaway verification checkouts of a release: each directory goes
        // once untouched for a week (the entry itself is only their parent).
        Policy::ExpireEntry { .. }
            if class == Class::ReleaseArtifacts && name == RELEASE_VERIFICATION_DIRECTORY =>
        {
            Policy::LruChildren {
                idle: RELEASE_VERIFICATION_EXPIRY,
                expire: Some(RELEASE_VERIFICATION_EXPIRY),
            }
        }
        Policy::LruChildren { idle, .. }
            if class == Class::ToolCaches && name == crate::node_compile_cache::CACHE_DIRECTORY =>
        {
            Policy::DailyChildren {
                idle,
                expire: NODE_COMPILE_CACHE_EXPIRY,
                past_day_idle: NODE_COMPILE_CACHE_PAST_DAY_IDLE,
            }
        }
        policy => policy,
    }
}
