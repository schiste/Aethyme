//! The retention policy.

use super::*;

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct RetentionPolicy {
    pub schema_version: u32,
    pub terminal_events_days: u32,
    pub gate_results_days: u32,
    pub terminal_merge_queue_days: u32,
    pub command_metrics_days: u32,
    /// Days an unverified promoted publication may remain outstanding before
    /// it becomes an explicit terminal expiry rather than an eternal blocker.
    pub publication_exposure_days: u32,
    /// Soft repository storage budget. `0` disables budget warnings.
    pub retained_bytes_budget: u64,
    /// Idle days before a closed session's unproven worktree is eligible for
    /// GC. Worktrees with representation proof are eligible regardless of age;
    /// build caches use `artifact_reclaim_days` instead. This does not affect
    /// committed work or authorize removal without provenance proof.
    pub closed_worktrees_days: u32,
    /// Hours a state-only closed session's worktree is kept before `gc plan`
    /// may propose removing it, even when it is clean and its work has
    /// landed. `finish close` keeps the checkout on purpose, and an agent
    /// that closed one a minute ago may still be about to look at it. `0`
    /// means no grace period; like every worktree proposal, this never
    /// authorizes removing a dirty or unrepresented checkout.
    pub closed_worktree_grace_hours: u32,
    /// Automatically remove safe, broker-owned worktrees when `finish` closes
    /// a session. Set false to retain them for inspection or reuse; manual
    /// cleanup remains available, and unsafe or unproven work is never removed.
    pub auto_cleanup_worktrees_on_finish: bool,
    /// When enabled, the automatic cleaner may replace a full, safely owned
    /// closed checkout with a verified compact recovery archive before the
    /// ordinary checkout grace expires. The archive carries its own immutable
    /// minimum retention floor; this is off by default.
    pub compact_closed_worktrees: bool,
    /// Idle days before a closed session's build caches are reclaimed without
    /// confirmation. This does not affect committed work or the worktree
    /// itself; a maintainer may raise it to trade disk space for faster reuse.
    pub artifact_reclaim_days: u32,
    pub orphan_worktree_roots_days: u32,
    /// Hours a session may go without any evidence of a working agent
    /// before the broker concludes the agent is gone and stops letting
    /// the session pin its worktree and branch. `0` disables the lane and
    /// restores the previous unbounded hold.
    ///
    /// This only makes a worktree a cleanup *candidate*. Dirty trees,
    /// unpromoted commits, and unproven provenance still block removal, so
    /// raising this trades disk against how long a dead session's disk is
    /// held -- never against whether committed work survives.
    pub session_abandoned_after_hours: u32,
    /// Hours of inactivity before a clean, recorded-as-landed session with
    /// a proven-gone holder can enter the normal guarded retirement path.
    /// Zero disables early landed-session retirement.
    pub session_landed_after_hours: u32,
    /// Hours of inactivity, counted from the later of the session's last
    /// activity and the merge of its last pull request, before a spawned
    /// session whose every recorded pull request is merged, whose HEAD is
    /// proven landed on the fetched default branch and whose checkout is clean
    /// is closed automatically, as `finish` would close it. It shortens
    /// `session_landed_after_hours` for that case only and keeps every one of
    /// its proofs, and additionally requires that no gate, queue entry,
    /// operation, preparation or artifact producer of the session is running.
    /// Zero disables this earlier path.
    pub session_merged_after_hours: u32,
    /// Hours of inactivity before a session that never did any work closes,
    /// instead of `session_abandoned_after_hours`: its branch HEAD is still
    /// its diff base, its checkout holds no uncommitted or untracked
    /// non-ignored content, its recorded holder is gone past the lease stale
    /// grace, and it holds no explicit claim, unresolved operation, running
    /// preparation, merge-queue entry or open pull request. A session with no
    /// recorded holder keeps the full window. Never longer than the main
    /// window; `0` disables this earlier path, as does
    /// `session_abandoned_after_hours = 0`.
    pub session_no_work_abandoned_after_hours: u32,
    /// Opt in to guarded expiry of versioned task ownership after upgrading
    /// and draining older clients. Legacy or unknown holder evidence remains
    /// protected. This changes metadata eligibility, never deletion proofs.
    pub expire_abandoned_task_leases: bool,
    /// Legacy configuration field retained so older `.aethyme/broker.toml`
    /// files continue to parse. Autonomous sweeps always preserve caches from
    /// open sessions because quiet-agent time and shallow directory timestamps
    /// cannot prove that a deep build output tree is unused.
    pub idle_session_artifact_hours: u32,
    /// Wall-clock budget for the autonomous artifact sweep. `0` disables it.
    pub artifact_sweep_budget_ms: u64,
    /// Proactive free-space reserve for bounded cache maintenance, sampled
    /// independently on discovered placement and cache volumes. Foreground
    /// sampling is bounded; detached continuation includes recorded session roots.
    /// This is a scheduling signal,
    /// never authority to delete active or unproven data. Values below gate
    /// headroom retain that existing safety threshold.
    pub artifact_sweep_headroom_bytes: u64,
    /// Minimum spacing between autonomous artifact sweeps.
    pub artifact_sweep_interval_hours: u32,
    /// Additional single-component directory names that may be treated as
    /// regenerable artifacts. This is additive to the built-in catalog; an
    /// operator cannot use configuration to weaken a built-in witness.
    pub artefact_directories: Vec<String>,
    pub startup_budget_ms: u64,
    /// Wall-clock budget a *routine* check -- `broker status`, `doctor` --
    /// may spend measuring one directory it has never sized. `0` disables
    /// warming -- no walk clears a deadline that has already passed -- leaving
    /// routine totals frozen at whatever `gc plan` last recorded.
    ///
    /// This is not a budget for sizing everything. Routine checks read
    /// recorded sizes and walk nothing; this buys exactly one measurement per
    /// pass so a machine nobody audits still converges on knowing its own
    /// size. The ceiling is deliberately small: a routine check that can
    /// afford the whole walk has become the expensive walk again (#176).
    pub routine_size_budget_ms: u64,
    /// How long a recorded directory size is treated as current. Past this, a
    /// routine check prefers to spend its measurement budget refreshing it.
    pub size_record_ttl_hours: u32,
    /// Days a recovery archive written by `finish cleanup resolve --archive`
    /// is kept before `gc plan` proposes it. `0` keeps every archive.
    ///
    /// Archives hold work that exists nowhere else by construction, so this
    /// only ever makes one a *reviewed* candidate: nothing removes an archive
    /// without an operator confirming the plan that names it. An archive
    /// whose commits have since landed and that holds no uncommitted changes
    /// is proposed before this age, because nothing in it is unique any more.
    pub recovery_archive_days: u32,
    /// Bytes of *older* gate cache entries `gc plan` leaves in place (#295).
    /// The most recently used entry of each kind and every entry a running
    /// gate holds are kept outside this budget. Older idle entries are kept
    /// most-recently-used first until the next would exceed it; that entry and
    /// every older one are proposed. `0` proposes every older idle entry.
    pub gate_cache_bytes_budget: u64,
}
