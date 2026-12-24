//! Building the resource pressure report.

use super::*;

impl Report {
    pub(crate) fn over_budget(session_count: usize) -> Self {
        Self {
            schema: "aethyme.resource-pressure/v1",
            observation: "read_only_not_cleanup_authority",
            session_count,
            omitted_groups: 0,
            memory_observation: "session_inventory_over_budget",
            groups: Vec::new(),
            mcp: None,
            preparation_rotation_recovery: Vec::new(),
        }
    }

    /// Attribution only: with the session inventory over budget there is no
    /// broker evidence to protect active agents, so a reclaim is refused.
    pub(crate) fn attach_mcp_without_broker_evidence(&mut self) {
        self.mcp = MemorySnapshot::capture_rows()
            .map(|snapshot| mcp_processes::build(&snapshot.proc_rows()));
    }

    pub(crate) fn capture(owners: Vec<Owner>, reclaim: Option<ReclaimOptions>) -> Self {
        let snapshot = MemorySnapshot::capture();
        let evidence = broker_evidence(&owners, snapshot.as_ref());
        let mut report = Self::from_snapshot(owners, snapshot.as_ref());
        if let Some(snapshot) = snapshot.as_ref() {
            let mut mcp = mcp_processes::build(&snapshot.proc_rows());
            if let Some(options) = reclaim {
                mcp_processes::reclaim(
                    &mut mcp,
                    options,
                    &evidence,
                    &mut mcp_processes::SystemHost,
                );
            }
            report.mcp = Some(mcp);
        }
        report
    }

    pub(super) fn from_snapshot(owners: Vec<Owner>, snapshot: Option<&MemorySnapshot>) -> Self {
        let session_count = owners.len();
        let mut grouped: BTreeMap<(i64, String, String, i64), Vec<Owner>> = BTreeMap::new();
        for owner in owners {
            let key = owner.holder.as_ref().map_or_else(
                || (0, String::new(), String::new(), owner.session_id),
                |holder| {
                    (
                        holder.pid,
                        holder.started.clone(),
                        holder.command.clone(),
                        0,
                    )
                },
            );
            grouped.entry(key).or_default().push(owner);
        }
        let mut groups = Vec::new();
        // Include active-only roots when assigning descendants: nested active
        // agents must not inflate an inactive ancestor's attribution.
        let roots: BTreeSet<_> = grouped
            .values()
            .filter_map(|owners| {
                let holder = owners.first()?.holder.as_ref()?;
                (snapshot?.identities.process(holder.pid).as_ref() == Some(holder))
                    .then_some(holder.pid)
            })
            .collect();
        let totals = snapshot.and_then(|snapshot| snapshot.totals(&roots));
        let footprints = snapshot
            .filter(|_| totals.is_some())
            .map(|snapshot| snapshot.footprint_totals(&roots));
        for owners in grouped.into_values() {
            let inactive: Vec<_> = owners.iter().filter(|owner| owner.inactive).collect();
            if inactive.is_empty() {
                continue;
            }
            let holder = owners[0].holder.clone();
            let matched = holder.as_ref().is_some_and(|holder| {
                roots.contains(&holder.pid)
                    && snapshot.is_some_and(|snapshot| {
                        snapshot.identities.process(holder.pid).as_ref() == Some(holder)
                    })
            });
            let rss = holder
                .as_ref()
                .filter(|_| matched)
                .and_then(|holder| totals.as_ref()?.get(&holder.pid).copied());
            let footprint = holder
                .as_ref()
                .filter(|_| matched)
                .and_then(|holder| footprints.as_ref()?.get(&holder.pid).copied().flatten());
            let active_owner_count = owners.len() - inactive.len();
            groups.push(Group {
                holder_pid: holder.as_ref().map(|holder| holder.pid),
                inactive_session_ids: inactive
                    .iter()
                    .take(ID_LIMIT)
                    .map(|owner| owner.session_id)
                    .collect(),
                omitted_inactive_sessions: inactive.len().saturating_sub(ID_LIMIT),
                active_owner_count,
                oldest_idle_ms: inactive
                    .iter()
                    .map(|owner| owner.idle_ms)
                    .max()
                    .unwrap_or(0),
                agent_tree_rss_bytes: rss,
                agent_tree_footprint_bytes: footprint,
                swap_bytes: None,
                identity_observation: if holder.is_none() {
                    "unrecorded"
                } else if snapshot.is_none() {
                    "unavailable"
                } else if matched {
                    "matched"
                } else {
                    "not_matched"
                },
                recommendation: if active_owner_count > 0 {
                    "shared_with_active_sessions_review_individual_sessions"
                } else {
                    "review_inactive_sessions_no_automatic_termination"
                },
            });
        }
        groups.sort_by(|a, b| {
            b.agent_tree_footprint_bytes
                .cmp(&a.agent_tree_footprint_bytes)
                .then_with(|| b.agent_tree_rss_bytes.cmp(&a.agent_tree_rss_bytes))
                .then_with(|| b.oldest_idle_ms.cmp(&a.oldest_idle_ms))
                .then_with(|| a.inactive_session_ids.cmp(&b.inactive_session_ids))
        });
        let omitted_groups = groups.len().saturating_sub(GROUP_LIMIT);
        groups.truncate(GROUP_LIMIT);
        Self {
            schema: "aethyme.resource-pressure/v1",
            observation: "read_only_not_cleanup_authority",
            session_count,
            omitted_groups,
            memory_observation: if totals.is_some() {
                "complete_process_rss_sum_not_reclaimable_memory_swap_unmeasured"
            } else {
                "unavailable_or_incomplete_swap_unmeasured"
            },
            groups,
            mcp: None,
            preparation_rotation_recovery: Vec::new(),
        }
    }
}
