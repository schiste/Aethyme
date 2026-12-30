//! Explicit, observational memory diagnosis; never process or cleanup authority.

use crate::mcp_processes::{self, BrokerEvidence, McpReport, ProcRow, ReclaimOptions};
use crate::session_holder::{AgentProcess, ProcessTable};
use std::collections::{BTreeMap, BTreeSet};
use std::process::Command;
use std::time::Duration;

mod footprint;
mod report;
mod snapshot_parse;
mod snapshot_totals;
mod usage;

pub(crate) use usage::{ProcessUsage, process_usage};

#[cfg(target_os = "macos")]
#[cfg(test)]
use footprint::physical_footprint;
#[cfg(target_os = "macos")]
pub(crate) use footprint::physical_footprints;
#[cfg(not(target_os = "macos"))]
pub(crate) use footprint::physical_footprints;

pub(crate) const SESSION_LIMIT: usize = 200;

const GROUP_LIMIT: usize = 20;

const ID_LIMIT: usize = 8;

const PROCESS_LIMIT: usize = 16_384;

pub(crate) struct Owner {
    pub session_id: i64,
    pub inactive: bool,
    pub idle_ms: i64,
    pub holder: Option<AgentProcess>,
}

// Observational inactivity only. A fresh command or Git metadata protects an
// owner even if its recorded state was idle. A recently active owner whose PID
// disappeared stays protected until idle age; no per-owner liveness probe runs.
pub(crate) fn activity(
    status: crate::SessionStatus,
    recorded_ms: i64,
    metadata_ms: Option<i64>,
    now_ms: i64,
) -> (bool, i64) {
    let latest = metadata_ms.unwrap_or(0).max(recorded_ms);
    let idle_ms = now_ms.saturating_sub(latest).max(0);
    let inactive = match status {
        crate::SessionStatus::Active | crate::SessionStatus::Idle | crate::SessionStatus::Stale => {
            idle_ms > crate::broker::IDLE_AFTER_MS
        }
        crate::SessionStatus::Exited => true,
        _ => false,
    };
    (inactive, idle_ms)
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct Report {
    schema: &'static str,
    observation: &'static str,
    session_count: usize,
    omitted_groups: usize,
    memory_observation: &'static str,
    groups: Vec<Group>,
    /// MCP server processes and their browser children, attributed to the
    /// agent process that owns them. Additive to the v1 schema; `null` when
    /// the process table could not be read.
    mcp: Option<McpReport>,
    /// Shared preparation-cache rotation recoveries recorded on this host
    /// (#1236); empty when none is recorded.
    pub(crate) preparation_rotation_recovery: Vec<crate::RotationRecoveryRecord>,
}

#[derive(Debug, serde::Serialize)]
struct Group {
    holder_pid: Option<i64>,
    inactive_session_ids: Vec<i64>,
    omitted_inactive_sessions: usize,
    active_owner_count: usize,
    oldest_idle_ms: i64,
    // Sum of process RSS, not private memory or reclaimable bytes. Shared pages
    // can appear in more than one process's RSS even within a single tree.
    agent_tree_rss_bytes: Option<u64>,
    // Sum of each process's kernel-ledger physical footprint: its private
    // memory whether resident, compressed or swapped out. On a host that is
    // paging, RSS shrinks as pages are compressed while this does not.
    agent_tree_footprint_bytes: Option<u64>,
    swap_bytes: Option<u64>,
    identity_observation: &'static str,
    recommendation: &'static str,
}

struct MemorySnapshot {
    identities: ProcessTable,
    rows: BTreeMap<i64, (i64, u64)>,
    // Physical footprint per pid. `None` when this platform has no such
    // ledger; a pid absent from the map could not be read.
    footprints: Option<BTreeMap<i64, u64>>,
}

/// What the broker records about each agent pid whose recorded identity still
/// matches the live process; a pid whose identity differs lends no evidence.
fn broker_evidence(
    owners: &[Owner],
    snapshot: Option<&MemorySnapshot>,
) -> BTreeMap<i64, BrokerEvidence> {
    let mut evidence: BTreeMap<i64, BrokerEvidence> = BTreeMap::new();
    let Some(snapshot) = snapshot else {
        return evidence;
    };
    for owner in owners {
        let Some(holder) = owner.holder.as_ref() else {
            continue;
        };
        if snapshot.identities.process(holder.pid).as_ref() != Some(holder) {
            continue;
        }
        let entry = evidence.entry(holder.pid).or_default();
        entry.active_owner |= !owner.inactive;
        entry.min_idle_ms = Some(
            entry
                .min_idle_ms
                .map_or(owner.idle_ms, |seen| seen.min(owner.idle_ms)),
        );
    }
    evidence
}

/// The process table as plain rows, for MCP attribution.
pub(crate) fn capture_proc_rows() -> Option<Vec<ProcRow>> {
    MemorySnapshot::capture_rows().map(|snapshot| snapshot.proc_rows())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn activity_uses_recent_metadata_and_never_infers_process_death() {
        use crate::SessionStatus::{Active, Exited, Idle, Stale};
        let now = 2_000_000;
        let old = now - crate::broker::IDLE_AFTER_MS - 1;
        assert_eq!(activity(Active, old, None, now), (true, now - old));
        assert_eq!(activity(Active, now, None, now), (false, 0));
        assert_eq!(activity(Idle, old, Some(now), now), (false, 0));
        assert_eq!(activity(Stale, now, None, now), (false, 0));
        assert_eq!(activity(Exited, now, None, now), (true, 0));
        assert_eq!(activity(Active, now + 1, None, now), (false, 0));
        assert_eq!(
            activity(Active, now - crate::broker::IDLE_AFTER_MS, None, now),
            (false, crate::broker::IDLE_AFTER_MS)
        );
    }

    fn snapshot() -> MemorySnapshot {
        MemorySnapshot::parse("10 0 100 Mon Oct 5 12:00:00 2026 codex\n11 10 20 Mon Oct 5 12:00:01 2026 child\n12 10 30 Mon Oct 5 12:00:02 2026 codex\n13 12 40 Mon Oct 5 12:00:03 2026 child\n").unwrap()
    }
    fn owner(id: i64, pid: i64, inactive: bool, snapshot: &MemorySnapshot) -> Owner {
        Owner {
            session_id: id,
            inactive,
            idle_ms: id,
            holder: snapshot.identities.process(pid),
        }
    }
    #[test]
    fn shared_holders_count_rss_once_and_protect_active_owners() {
        let snapshot = snapshot();
        let report = Report::from_snapshot(
            vec![
                owner(1, 10, true, &snapshot),
                owner(2, 10, false, &snapshot),
                owner(3, 12, true, &snapshot),
            ],
            Some(&snapshot),
        );
        assert_eq!(report.groups.len(), 2);
        assert_eq!(report.groups[0].agent_tree_rss_bytes, Some(120 * 1024));
        assert_eq!(report.groups[0].active_owner_count, 1);
        assert_eq!(report.groups[0].inactive_session_ids, [1]);
        assert_eq!(report.groups[1].agent_tree_rss_bytes, Some(70 * 1024));
        assert!(
            report.groups[0]
                .recommendation
                .contains("shared_with_active")
        );
        assert!(report.groups.iter().all(|group| group.swap_bytes.is_none()));
    }
    #[test]
    fn reused_pid_and_missing_evidence_never_mean_zero_memory() {
        let snapshot = snapshot();
        let mut stale = owner(1, 10, true, &snapshot);
        stale.holder.as_mut().unwrap().started.push_str(" old");
        let report = Report::from_snapshot(vec![stale], Some(&snapshot));
        assert_eq!(report.groups[0].identity_observation, "not_matched");
        assert_eq!(report.groups[0].agent_tree_rss_bytes, None);
        let report = Report::from_snapshot(vec![owner(1, 10, true, &snapshot)], None);
        assert_eq!(report.groups[0].identity_observation, "unavailable");
        assert_eq!(report.groups[0].agent_tree_rss_bytes, None);
    }
    #[test]
    fn active_only_nested_owner_is_not_charged_to_the_inactive_ancestor() {
        let snapshot = snapshot();
        let report = Report::from_snapshot(
            vec![
                owner(1, 10, true, &snapshot),
                owner(2, 12, false, &snapshot),
            ],
            Some(&snapshot),
        );
        assert_eq!(report.groups.len(), 1);
        assert_eq!(report.groups[0].agent_tree_rss_bytes, Some(120 * 1024));
        assert_eq!(report.groups[0].active_owner_count, 0);
        let report = Report::from_snapshot(
            (1..=12).map(|id| owner(id, 10, true, &snapshot)).collect(),
            Some(&snapshot),
        );
        assert_eq!(report.groups.len(), 1);
        assert_eq!(report.groups[0].inactive_session_ids.len(), 8);
        assert_eq!(report.groups[0].omitted_inactive_sessions, 4);
        assert_eq!(report.groups[0].agent_tree_rss_bytes, Some(190 * 1024));
    }

    #[test]
    fn malformed_duplicate_overflow_and_cycles_refuse_memory_totals() {
        for text in [
            "garbage",
            "10 0 -1 Mon Oct 5 12:00:00 2026 codex",
            "10 0 18446744073709551615 Mon Oct 5 12:00:00 2026 codex",
            "10 0 1 Mon Oct 5 12:00:00 2026 codex\n10 0 1 Mon Oct 5 12:00:00 2026 codex",
        ] {
            assert!(MemorySnapshot::parse(text).is_none());
        }
        let cycle = MemorySnapshot::parse(
            "10 11 1 Mon Oct 5 12:00:00 2026 x\n11 10 1 Mon Oct 5 12:00:00 2026 y",
        )
        .unwrap();
        assert!(cycle.totals(&BTreeSet::new()).is_none());
    }
    #[test]
    fn footprint_is_summed_per_tree_ranks_first_and_is_unknown_when_any_process_is() {
        let mut snapshot = snapshot();
        let owners = |snapshot: &MemorySnapshot| {
            vec![owner(1, 10, true, snapshot), owner(3, 12, true, snapshot)]
        };
        // No footprint ledger on this platform: RSS still ranks the groups.
        let report = Report::from_snapshot(owners(&snapshot), Some(&snapshot));
        assert!(
            report
                .groups
                .iter()
                .all(|group| group.agent_tree_footprint_bytes.is_none())
        );
        assert_eq!(report.groups[0].agent_tree_rss_bytes, Some(120 * 1024));

        // The smaller-RSS tree holds more once compressed pages are counted.
        snapshot.footprints = Some(BTreeMap::from([(10, 5), (11, 6), (12, 700), (13, 800)]));
        let report = Report::from_snapshot(owners(&snapshot), Some(&snapshot));
        assert_eq!(report.groups[0].inactive_session_ids, [3]);
        assert_eq!(report.groups[0].agent_tree_footprint_bytes, Some(1500));
        assert_eq!(report.groups[0].agent_tree_rss_bytes, Some(70 * 1024));
        assert_eq!(report.groups[1].agent_tree_footprint_bytes, Some(11));

        // One unreadable process leaves only its own tree unknown.
        snapshot.footprints = Some(BTreeMap::from([(10, 5), (11, 6), (12, 700)]));
        let report = Report::from_snapshot(owners(&snapshot), Some(&snapshot));
        assert_eq!(report.groups[0].inactive_session_ids, [1]);
        assert_eq!(report.groups[0].agent_tree_footprint_bytes, Some(11));
        assert_eq!(report.groups[1].agent_tree_footprint_bytes, None);
        assert_eq!(report.groups[1].agent_tree_rss_bytes, Some(70 * 1024));

        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["groups"][0]["agent_tree_footprint_bytes"], 11);
        assert_eq!(
            json["groups"][1]["agent_tree_footprint_bytes"],
            serde_json::Value::Null
        );
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn this_process_has_a_footprint_and_a_missing_process_holds_nothing() {
        assert!(physical_footprint(i64::from(std::process::id())).unwrap() > 0);
        assert_eq!(physical_footprint(i64::from(i32::MAX)), Some(0));
    }
    #[test]
    fn omitted_groups_and_session_ids_are_explicit_and_no_commands_leak() {
        let report = Report::from_snapshot(
            (1..=25)
                .map(|id| Owner {
                    session_id: id,
                    inactive: true,
                    idle_ms: id,
                    holder: None,
                })
                .collect(),
            None,
        );
        assert_eq!(report.groups.len(), GROUP_LIMIT);
        assert_eq!(report.omitted_groups, 5);
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(
            json["groups"][0]["agent_tree_rss_bytes"],
            serde_json::Value::Null
        );
        assert!(json["groups"][0].get("holder").is_none());
        assert_eq!(
            Report::over_budget(201).memory_observation,
            "session_inventory_over_budget"
        );
    }
}
