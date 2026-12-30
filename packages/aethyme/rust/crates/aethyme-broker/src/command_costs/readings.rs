//! One look at every shell command agents are running.

use super::label::label;
use crate::resource_pressure::{ProcessUsage, process_usage};
use crate::session_holder::{AgentProcess, ProcessTable};
use std::collections::{BTreeMap, BTreeSet};

/// A command and what it uses now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Reading {
    /// The process the agent started for it, usually a shell, and when.
    pub(super) shell: (i64, u64),
    pub(super) agent_pid: i64,
    pub(super) mib: u64,
    pub(super) cpu_ms: u64,
    pub(super) processes: u32,
    pub(super) queued: bool,
    pub(super) pids: Vec<i64>,
    pub(super) largest_pid: i64,
    pub(super) largest_mib: u64,
    /// The names of the step and of its largest process; `None` while only
    /// shells and wrappers run.
    pub(super) names: Option<(String, String)>,
}

const MIB: u64 = 1024 * 1024;

/// The shell commands in `table`, each with all its processes.
pub(super) fn running_commands(table: &ProcessTable) -> Vec<Reading> {
    let agents: BTreeSet<i64> = table.agent_pids().into_iter().collect();
    let mut trees: BTreeMap<i64, Vec<(Vec<AgentProcess>, ProcessUsage)>> = BTreeMap::new();
    for pid in table.pids().filter(|pid| !agents.contains(pid)) {
        let Some(lineage) = table.lineage_to_agent_root(pid) else {
            continue;
        };
        let Some(shell) = root_of(&lineage, &agents, started_later) else {
            continue;
        };
        if let Some(usage) = process_usage(pid) {
            trees.entry(shell).or_default().push((lineage, usage));
        }
    }
    trees
        .into_iter()
        .filter_map(|(shell, tree)| {
            let start = crate::gates::process_start_time(i32::try_from(shell).ok()?)?;
            reading((shell, start), &tree)
        })
        .collect()
}

/// The process an agent started for a command, above or at the first process
/// of `lineage`. A shell given one simple command replaces itself with it, so
/// this need not be a shell. `None` for an agent's servers and helpers, which
/// are no commands; `later` tells whether a process started well after the
/// agent, as helpers do not.
pub(super) fn root_of(
    lineage: &[AgentProcess],
    agents: &BTreeSet<i64>,
    later: impl Fn(i64, i64) -> bool,
) -> Option<i64> {
    let at = lineage
        .iter()
        .position(|process| agents.contains(&process.pid))?
        .checked_sub(1)?;
    let first = lineage[at].command.split_whitespace().next()?;
    let name = first.rsplit('/').next()?.trim_start_matches('-');
    let server = lineage[..=at]
        .iter()
        .any(|process| crate::mcp_processes::classify_server(&process.command).is_some());
    let command = match name {
        "sh" | "bash" | "zsh" | "fish" => true,
        "caffeinate" | "node_repl" => false,
        // An ended process that nobody has waited for.
        _ if name.starts_with('(') => false,
        _ => later(lineage[at].pid, lineage[at + 1].pid),
    };
    (command && !server).then_some(lineage[at].pid)
}

/// Whether `pid` started more than half a minute after `agent`.
fn started_later(pid: i64, agent: i64) -> bool {
    let start = |pid| crate::gates::process_start_time(i32::try_from(pid).ok()?);
    // Microseconds on macOS, the only platform with readings.
    matches!((start(pid), start(agent)), (Some(own), Some(agent)) if own > agent + 30_000_000)
}

/// Add one command's processes up. `tree` holds each with its ancestors.
pub(super) fn reading(
    shell: (i64, u64),
    tree: &[(Vec<AgentProcess>, ProcessUsage)],
) -> Option<Reading> {
    let (lineage, largest) = tree.iter().max_by_key(|(_, usage)| usage.footprint_bytes)?;
    let depth = lineage.iter().position(|process| process.pid == shell.0)?;
    let own = &lineage[..=depth];
    let step = own.iter().rev().find_map(|process| label(&process.command));
    let program = own.iter().find_map(|process| label(&process.command));
    let queued = |process: &AgentProcess| {
        let mut words = process.command.split_whitespace();
        words.next().is_some_and(|word| word.ends_with("aethyme"))
            && process.command.contains(" resources run ")
    };
    Some(Reading {
        shell,
        agent_pid: lineage.last()?.pid,
        mib: tree
            .iter()
            .map(|(_, usage)| usage.footprint_bytes)
            .sum::<u64>()
            / MIB,
        cpu_ms: tree.iter().map(|(_, usage)| usage.cpu_ms).sum(),
        processes: u32::try_from(tree.len()).unwrap_or(u32::MAX),
        queued: tree.iter().any(|(lineage, _)| queued(&lineage[0])),
        pids: tree.iter().map(|(lineage, _)| lineage[0].pid).collect(),
        largest_pid: lineage[0].pid,
        largest_mib: largest.footprint_bytes / MIB,
        names: step.zip(program),
    })
}
