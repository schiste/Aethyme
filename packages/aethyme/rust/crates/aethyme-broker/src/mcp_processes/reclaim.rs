//! Judging idle units and reclaiming them.

use super::*;

/// Decide each agent, and with `apply` signal the eligible units.
pub(crate) fn reclaim(
    report: &mut McpReport,
    options: ReclaimOptions,
    broker: &BTreeMap<i64, BrokerEvidence>,
    host: &mut dyn Host,
) {
    let idle_floor_ms = i64::try_from(options.idle_hours)
        .unwrap_or(i64::MAX)
        .saturating_mul(3_600_000);
    let candidates: Vec<i64> = report
        .trees
        .iter()
        .filter(|(_, trees)| trees.iter().any(|tree| tree.direct))
        .map(|(agent, _)| *agent)
        .collect();
    let (first, second) = {
        let _span = crate::phase_telemetry::span("mcp_reclaim_idle_sample");
        let first = host.activity(&candidates);
        host.pause(SAMPLE_GAP);
        (first, host.activity(&candidates))
    };
    let kind_of: HashMap<i64, &'static str> = report
        .agents
        .iter()
        .map(|agent| (agent.agent_pid, agent.agent_kind))
        .collect();
    let mut totals = ReclaimTotals::default();
    let mut plans: Vec<AgentPlan> = Vec::new();
    for agent in &candidates {
        let reasons_and_idle = judge(
            &first.get(agent).cloned().unwrap_or_default(),
            &second.get(agent).cloned().unwrap_or_default(),
            broker.get(agent).copied(),
            idle_floor_ms,
        );
        let (idle_ms, reasons) = reasons_and_idle;
        let units: Vec<UnitPlan> = report.trees[agent]
            .iter()
            .filter(|tree| tree.direct)
            .map(|tree| UnitPlan {
                root_pid: tree.root.pid,
                kind: tree.kind.as_str(),
                process_count: tree.pids.len(),
                rss_bytes: tree.rss_bytes,
                processes: Vec::new(),
            })
            .collect();
        totals.agents_considered += 1;
        let eligible = reasons.is_empty();
        if eligible {
            totals.agents_eligible += 1;
            crate::phase_telemetry::add("mcp_reclaim_agent_eligible", Duration::ZERO);
            totals.units += units.len();
            totals.processes += units.iter().map(|unit| unit.process_count).sum::<usize>();
            totals.rss_bytes += units.iter().map(|unit| unit.rss_bytes).sum::<u64>();
        }
        plans.push(AgentPlan {
            agent_pid: *agent,
            agent_kind: kind_of.get(agent).copied().unwrap_or("agent"),
            eligible,
            idle_ms,
            reasons,
            units,
        });
    }
    if options.apply {
        apply(report, &mut plans, &mut totals, host);
    } else {
        for plan in plans.iter_mut().filter(|plan| plan.eligible) {
            let trees = &report.trees[&plan.agent_pid];
            for unit in &mut plan.units {
                if let Some(tree) = trees.iter().find(|tree| tree.root.pid == unit.root_pid) {
                    unit.processes = tree
                        .pids
                        .iter()
                        .map(|pid| ProcessOutcome {
                            pid: *pid,
                            outcome: Outcome::WouldTerminate,
                        })
                        .collect();
                }
            }
        }
    }
    plans.sort_by(|a, b| {
        b.eligible
            .cmp(&a.eligible)
            .then_with(|| a.agent_pid.cmp(&b.agent_pid))
    });
    report.reclaim = Some(Reclaim {
        mode: if options.apply { "apply" } else { "dry_run" },
        idle_hours: options.idle_hours,
        grace_seconds: GRACE.as_secs(),
        idle_signal: IDLE_SIGNAL,
        restart_note: RESTART_NOTE,
        agents: plans,
        totals,
    });
}

/// Idle time and the reasons an agent is kept (none when eligible).
pub(super) fn judge(
    first: &Activity,
    second: &Activity,
    broker: Option<BrokerEvidence>,
    idle_floor_ms: i64,
) -> (Option<i64>, Vec<&'static str>) {
    let mut reasons = Vec::new();
    let mut idle = second.tty_idle_ms;
    if let Some(evidence) = broker {
        if evidence.active_owner {
            reasons.push("active_broker_session");
        }
        idle = match (idle, evidence.min_idle_ms) {
            (Some(tty), Some(session)) => Some(tty.min(session)),
            (tty, session) => tty.or(session),
        };
    }
    match idle {
        None => reasons.push("no_idle_evidence"),
        Some(ms) if ms < idle_floor_ms => reasons.push("not_idle_long_enough"),
        Some(_) => {}
    }
    match (first.cpu_seconds, second.cpu_seconds) {
        (Some(a), Some(b)) if (b - a).abs() < f64::EPSILON => {}
        (Some(_), Some(_)) => reasons.push("cpu_advancing"),
        _ => reasons.push("cpu_unknown"),
    }
    (idle, reasons)
}

pub(super) fn identity_matches(row: &ProcRow, planned: &ProcRow) -> bool {
    row.started == planned.started && row.command == planned.command
}
