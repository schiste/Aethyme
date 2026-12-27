//! Signalling the processes a reclaim pass selected.

use super::*;

pub(super) fn apply(
    report: &McpReport,
    plans: &mut [AgentPlan],
    totals: &mut ReclaimTotals,
    host: &mut dyn Host,
) {
    let own = i64::from(std::process::id());
    // Planned identity of every process in an eligible tree.
    let mut planned: BTreeMap<i64, ProcRow> = BTreeMap::new();
    let Some(fresh) = host.table() else {
        for plan in plans.iter().filter(|plan| plan.eligible) {
            totals.skipped_or_failed += plan.units.iter().map(|u| u.process_count).sum::<usize>();
        }
        for plan in plans.iter_mut().filter(|plan| plan.eligible) {
            plan.reasons
                .push("process_table_unavailable_nothing_signalled");
            plan.eligible = false;
        }
        return;
    };
    let table = Table::new(&fresh);
    let _signal = crate::phase_telemetry::span("mcp_reclaim_signal");
    let mut signalled: Vec<i64> = Vec::new();
    for plan in plans.iter_mut().filter(|plan| plan.eligible) {
        let agent_row = table.rows.get(&plan.agent_pid).copied().cloned();
        for unit in &mut plan.units {
            let Some(tree) = report.trees[&plan.agent_pid]
                .iter()
                .find(|tree| tree.root.pid == unit.root_pid)
            else {
                continue;
            };
            // The unit is still the same server, still owned by the agent.
            let root_ok =
                table.rows.get(&tree.root.pid).is_some_and(|row| {
                    identity_matches(row, &tree.root) && row.ppid == plan.agent_pid
                }) && agent_row.is_some();
            // Children first, root last.
            let mut members = if root_ok {
                table.subtree(tree.root.pid)
            } else {
                Vec::new()
            };
            members.sort_by_key(|pid| std::cmp::Reverse(table.depth(*pid)));
            if !root_ok {
                unit.processes = tree
                    .pids
                    .iter()
                    .map(|pid| ProcessOutcome {
                        pid: *pid,
                        outcome: Outcome::IdentityChanged,
                    })
                    .collect();
                totals.skipped_or_failed += unit.processes.len();
                continue;
            }
            for pid in members {
                let safe =
                    pid > 1 && pid != own && pid != plan.agent_pid && !agents_contains(&fresh, pid);
                let outcome = if !safe {
                    Outcome::IdentityChanged
                } else {
                    match host.signal(pid, false) {
                        Ok(()) => {
                            signalled.push(pid);
                            planned.insert(pid, table.rows[&pid].clone());
                            totals.terminated += 1;
                            crate::phase_telemetry::add(
                                "mcp_reclaim_process_terminated",
                                Duration::ZERO,
                            );
                            Outcome::Terminated
                        }
                        Err(error) if no_such_process(&error) => Outcome::Gone,
                        Err(_) => Outcome::SignalFailed,
                    }
                };
                if matches!(outcome, Outcome::IdentityChanged | Outcome::SignalFailed) {
                    totals.skipped_or_failed += 1;
                }
                unit.processes.push(ProcessOutcome { pid, outcome });
            }
        }
    }
    if signalled.is_empty() {
        return;
    }
    {
        let _grace = crate::phase_telemetry::span("mcp_reclaim_grace_wait");
        host.pause(GRACE);
    }
    let after = host.table().unwrap_or_default();
    let after_table = Table::new(&after);
    for plan in plans.iter_mut().filter(|plan| plan.eligible) {
        for unit in &mut plan.units {
            for process in &mut unit.processes {
                if process.outcome != Outcome::Terminated {
                    continue;
                }
                let still = after_table
                    .rows
                    .get(&process.pid)
                    .zip(planned.get(&process.pid))
                    .is_some_and(|(row, original)| identity_matches(row, original));
                if !still {
                    process.outcome = Outcome::ExitedAfterTerm;
                    totals.exited_after_term += 1;
                    totals.terminated -= 1;
                    continue;
                }
                match host.signal(process.pid, true) {
                    Ok(()) => {
                        process.outcome = Outcome::Killed;
                        totals.killed += 1;
                        totals.terminated -= 1;
                        crate::phase_telemetry::add("mcp_reclaim_process_killed", Duration::ZERO);
                    }
                    Err(error) if no_such_process(&error) => {
                        process.outcome = Outcome::ExitedAfterTerm;
                        totals.exited_after_term += 1;
                        totals.terminated -= 1;
                    }
                    Err(_) => {
                        process.outcome = Outcome::SignalFailed;
                        totals.skipped_or_failed += 1;
                        totals.terminated -= 1;
                    }
                }
            }
        }
    }
}

fn no_such_process(error: &std::io::Error) -> bool {
    #[cfg(unix)]
    {
        error.raw_os_error() == Some(libc::ESRCH)
    }
    #[cfg(not(unix))]
    {
        error.kind() == std::io::ErrorKind::NotFound
    }
}

fn agents_contains(rows: &[ProcRow], pid: i64) -> bool {
    rows.iter()
        .any(|row| row.pid == pid && agent_kind(&row.command).is_some())
}

/// Parse `ps -o time` text: `[[dd-]hh:]mm:ss[.ff]` (Linux) or `h:mm.ss`
/// style (macOS) into seconds.
pub(crate) fn parse_cpu_seconds(text: &str) -> Option<f64> {
    let (days, rest) = match text.split_once('-') {
        Some((days, rest)) => (days.parse::<f64>().ok()?, rest),
        None => (0.0, text),
    };
    let mut total = 0.0;
    for part in rest.split(':') {
        total = total * 60.0 + part.parse::<f64>().ok()?;
    }
    Some(total + days * 86_400.0)
}
