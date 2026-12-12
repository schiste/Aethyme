//! MCP server processes and their browser children, attributed to the agent
//! process that owns them, and an opt-in, exact-PID reclaim of those held by
//! agents that have been idle.
//!
//! Every Codex or Claude Code process starts its own copy of every configured
//! stdio MCP server and keeps it until the agent exits. The servers (and the
//! Chrome processes some of them launch) are the agent's children, so the
//! parent chain names the owner.
//!
//! Observation only unless the caller asks for `--reclaim-mcp --apply`. The
//! reclaim signals only processes in a tree whose root is a classified MCP
//! server that is the direct child of an agent process, never the agent, and
//! re-reads the process table immediately before each signal so a reused PID
//! is not hit.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Duration;

/// Most agents listed individually; the rest are counted.
const AGENT_LIMIT: usize = 50;
/// Parent-chain depth bound; a longer or cyclic chain attributes nothing.
const CHAIN_LIMIT: usize = 64;
/// Wait between SIGTERM and SIGKILL.
pub(crate) const GRACE: Duration = Duration::from_secs(5);
/// Gap between the two CPU-time samples that prove an agent quiet.
pub(crate) const SAMPLE_GAP: Duration = Duration::from_secs(2);

/// What the caller said about reclaiming.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ReclaimOptions {
    pub idle_hours: u64,
    pub apply: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
pub(crate) enum ServerKind {
    MordorMcp,
    GoogleMcpServer,
    PlaywrightMcp,
    ChromeDevtoolsMcp,
    Chau7,
    OtherMcp,
}

impl ServerKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::MordorMcp => "mcp-mordor",
            Self::GoogleMcpServer => "google-mcp-server",
            Self::PlaywrightMcp => "playwright-mcp",
            Self::ChromeDevtoolsMcp => "chrome-devtools-mcp",
            Self::Chau7 => "chau7",
            Self::OtherMcp => "other-mcp",
        }
    }
}

/// One row of a process table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProcRow {
    pub pid: i64,
    pub ppid: i64,
    pub rss_bytes: u64,
    /// `ps -o lstart` text; with the pid it identifies one process.
    pub started: String,
    pub command: String,
}

fn argv0_basename(command: &str) -> &str {
    // The executable path may contain spaces ("Application Support"), so cut
    // at the first token that is not part of an absolute path only when the
    // path has no further `/`; the basename of the first token is enough to
    // recognise every launcher this module cares about.
    let first = command.split_whitespace().next().unwrap_or_default();
    first.rsplit('/').next().unwrap_or(first)
}

/// `codex` or `claude` when the process is an agent session.
pub(crate) fn agent_kind(command: &str) -> Option<&'static str> {
    let exe = argv0_basename(command);
    let mut args = command.split_whitespace().skip(1);
    match exe {
        "codex" => Some("codex"),
        // `claude --chrome-native-host` is Chrome's helper, not a session.
        "claude" if !command.contains("--chrome-native-host") => Some("claude"),
        "node" | "nodejs" | "bun" => {
            let script = args.find(|arg| !arg.starts_with('-'))?;
            if script.contains("@openai/codex") {
                Some("codex")
            } else if script.contains("@anthropic-ai/claude-code") {
                Some("claude")
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Tools that mention an MCP server's name without being one.
const NOT_A_SERVER: &[&str] = &[
    "rg", "grep", "egrep", "fgrep", "ag", "git", "cat", "tail", "head", "less", "more", "vim",
    "vi", "nano", "ps", "pgrep", "pkill", "kill", "sed", "awk", "find", "ls", "cargo", "rustc",
    "make", "sleep", "tee", "sh", "bash", "zsh", "dash", "fish", "lockf", "xargs", "env",
];

fn has_segment(command: &str, wanted: &str) -> bool {
    command
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|segment| segment.eq_ignore_ascii_case(wanted))
}

/// The server kind of a process, by command line. Agents, shells and
/// inspection tools are never servers.
pub(crate) fn classify_server(command: &str) -> Option<ServerKind> {
    if agent_kind(command).is_some() || NOT_A_SERVER.contains(&argv0_basename(command)) {
        return None;
    }
    let lower = command.to_ascii_lowercase();
    if !has_segment(&lower, "mcp") {
        return None;
    }
    Some(if lower.contains("mcp-mordor") {
        ServerKind::MordorMcp
    } else if lower.contains("google-mcp-server") {
        ServerKind::GoogleMcpServer
    } else if lower.contains("@playwright/mcp") || lower.contains("playwright-mcp") {
        ServerKind::PlaywrightMcp
    } else if lower.contains("chrome-devtools-mcp") {
        ServerKind::ChromeDevtoolsMcp
    } else if lower.contains("chau7") {
        ServerKind::Chau7
    } else {
        ServerKind::OtherMcp
    })
}

/// Chrome, Chromium and "Chrome for Testing" processes, including helpers.
pub(crate) fn is_browser(command: &str) -> bool {
    let lower = command.to_ascii_lowercase();
    lower.contains("google chrome")
        || lower.contains("chromium")
        || lower.contains("chrome for testing")
        || lower.contains("headless_shell")
        || lower.contains("chrome-headless-shell")
        || lower.contains("chrome_crashpad_handler")
}

/// A browser that only an MCP browser tool would have started.
fn is_tool_browser_orphan(command: &str) -> bool {
    let lower = command.to_ascii_lowercase();
    is_browser(command)
        && (lower.contains("ms-playwright")
            || lower.contains("chrome for testing")
            || lower.contains("headless_shell")
            || lower.contains("chrome-devtools-mcp")
            || lower.contains("mcp-chrome"))
}

// ---------------------------------------------------------------- tables

struct Table<'a> {
    rows: HashMap<i64, &'a ProcRow>,
    children: HashMap<i64, Vec<i64>>,
}

impl<'a> Table<'a> {
    fn new(rows: &'a [ProcRow]) -> Self {
        let mut by_pid = HashMap::new();
        let mut children: HashMap<i64, Vec<i64>> = HashMap::new();
        for row in rows {
            by_pid.insert(row.pid, row);
            children.entry(row.ppid).or_default().push(row.pid);
        }
        for list in children.values_mut() {
            list.sort_unstable();
        }
        Self {
            rows: by_pid,
            children,
        }
    }

    /// Ancestors of `pid`, nearest first; `None` for a cyclic or too-long
    /// chain (an unproven attribution is no attribution).
    fn ancestors(&self, pid: i64) -> Option<Vec<i64>> {
        let mut chain = Vec::new();
        let mut cursor = self.rows.get(&pid)?.ppid;
        while cursor > 1 {
            if chain.len() >= CHAIN_LIMIT || chain.contains(&cursor) || cursor == pid {
                return None;
            }
            let Some(row) = self.rows.get(&cursor) else {
                break;
            };
            chain.push(cursor);
            cursor = row.ppid;
        }
        Some(chain)
    }

    /// `pid` and every descendant, parents before children.
    fn subtree(&self, pid: i64) -> Vec<i64> {
        let mut out = vec![pid];
        let mut index = 0;
        while index < out.len() && out.len() <= 16_384 {
            if let Some(kids) = self.children.get(&out[index]) {
                for kid in kids {
                    if !out.contains(kid) {
                        out.push(*kid);
                    }
                }
            }
            index += 1;
        }
        out
    }

    fn depth(&self, pid: i64) -> usize {
        self.ancestors(pid).map_or(0, |chain| chain.len())
    }
}

// ---------------------------------------------------------------- report

#[derive(Debug, Default, Clone, serde::Serialize)]
pub(crate) struct KindTotals {
    servers: usize,
    processes: usize,
    rss_bytes: u64,
    browser_processes: usize,
    browser_rss_bytes: u64,
}

impl KindTotals {
    fn add_tree(&mut self, tree: &Tree) {
        self.servers += 1;
        self.processes += tree.pids.len();
        self.rss_bytes += tree.rss_bytes;
        self.browser_processes += tree.browser_processes;
        self.browser_rss_bytes += tree.browser_rss_bytes;
    }
}

/// One classified server root and everything below it.
#[derive(Debug, Clone)]
struct Tree {
    kind: ServerKind,
    root: ProcRow,
    pids: Vec<i64>,
    rss_bytes: u64,
    browser_processes: usize,
    browser_rss_bytes: u64,
    /// The root's parent is the owning agent itself.
    direct: bool,
}

#[derive(Debug, serde::Serialize)]
struct AgentMcp {
    agent_pid: i64,
    agent_kind: &'static str,
    mcp_servers: usize,
    process_count: usize,
    rss_bytes: u64,
    browser_process_count: usize,
    browser_rss_bytes: u64,
    by_kind: BTreeMap<&'static str, KindTotals>,
    /// Servers whose parent is not the agent itself (launched through a
    /// wrapper); counted above, never reclaimed.
    indirect_servers: usize,
}

#[derive(Debug, Default, serde::Serialize)]
struct Unattributed {
    mcp_servers: usize,
    by_kind: BTreeMap<&'static str, KindTotals>,
    orphan_browser_processes: usize,
    orphan_browser_rss_bytes: u64,
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct McpReport {
    observation: &'static str,
    agent_count: usize,
    omitted_agents: usize,
    agents: Vec<AgentMcp>,
    by_kind: BTreeMap<&'static str, KindTotals>,
    unattributed: Unattributed,
    #[serde(skip_serializing_if = "Option::is_none")]
    reclaim: Option<Reclaim>,
    #[serde(skip)]
    trees: BTreeMap<i64, Vec<Tree>>,
}

/// What the broker knows about a recorded agent holder pid.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct BrokerEvidence {
    /// An owner of this holder is not inactive.
    pub active_owner: bool,
    /// Smallest idle time over the holder's owners.
    pub min_idle_ms: Option<i64>,
}

pub(crate) fn build(rows: &[ProcRow]) -> McpReport {
    let _span = crate::phase_telemetry::span("mcp_process_attribution");
    let table = Table::new(rows);
    let agents: BTreeMap<i64, &'static str> = rows
        .iter()
        .filter_map(|row| Some((row.pid, agent_kind(&row.command)?)))
        .collect();
    let classified: BTreeMap<i64, ServerKind> = rows
        .iter()
        .filter_map(|row| Some((row.pid, classify_server(&row.command)?)))
        .collect();
    let mut trees: BTreeMap<i64, Vec<Tree>> = BTreeMap::new();
    let mut unattributed = Unattributed::default();
    let mut in_a_tree: BTreeSet<i64> = BTreeSet::new();
    for (&pid, &kind) in &classified {
        let Some(chain) = table.ancestors(pid) else {
            continue;
        };
        // Only the topmost classified process of a chain is a tree root.
        if chain
            .iter()
            .any(|ancestor| classified.contains_key(ancestor))
        {
            continue;
        }
        let row = table.rows[&pid];
        let pids = table.subtree(pid);
        let mut tree = Tree {
            kind,
            root: row.clone(),
            rss_bytes: 0,
            browser_processes: 0,
            browser_rss_bytes: 0,
            direct: false,
            pids: Vec::new(),
        };
        for member in &pids {
            let member_row = table.rows[member];
            tree.rss_bytes += member_row.rss_bytes;
            if is_browser(&member_row.command) {
                tree.browser_processes += 1;
                tree.browser_rss_bytes += member_row.rss_bytes;
            }
        }
        in_a_tree.extend(pids.iter().copied());
        tree.pids = pids;
        match chain.iter().find(|ancestor| agents.contains_key(ancestor)) {
            Some(&agent) => {
                tree.direct = row.ppid == agent;
                trees.entry(agent).or_default().push(tree);
            }
            None => {
                unattributed.mcp_servers += 1;
                unattributed
                    .by_kind
                    .entry(kind.as_str())
                    .or_default()
                    .add_tree(&tree);
            }
        }
    }
    for row in rows {
        if !in_a_tree.contains(&row.pid)
            && is_tool_browser_orphan(&row.command)
            && table
                .ancestors(row.pid)
                .is_some_and(|chain| !chain.iter().any(|ancestor| agents.contains_key(ancestor)))
        {
            unattributed.orphan_browser_processes += 1;
            unattributed.orphan_browser_rss_bytes += row.rss_bytes;
        }
    }
    let mut by_kind: BTreeMap<&'static str, KindTotals> = BTreeMap::new();
    let mut listed: Vec<AgentMcp> = Vec::new();
    for (&agent, agent_trees) in &trees {
        let mut entry = AgentMcp {
            agent_pid: agent,
            agent_kind: agents[&agent],
            mcp_servers: agent_trees.len(),
            process_count: 0,
            rss_bytes: 0,
            browser_process_count: 0,
            browser_rss_bytes: 0,
            by_kind: BTreeMap::new(),
            indirect_servers: agent_trees.iter().filter(|tree| !tree.direct).count(),
        };
        for tree in agent_trees {
            entry.process_count += tree.pids.len();
            entry.rss_bytes += tree.rss_bytes;
            entry.browser_process_count += tree.browser_processes;
            entry.browser_rss_bytes += tree.browser_rss_bytes;
            entry
                .by_kind
                .entry(tree.kind.as_str())
                .or_default()
                .add_tree(tree);
            by_kind
                .entry(tree.kind.as_str())
                .or_default()
                .add_tree(tree);
        }
        listed.push(entry);
    }
    listed.sort_by(|a, b| {
        b.rss_bytes
            .cmp(&a.rss_bytes)
            .then_with(|| a.agent_pid.cmp(&b.agent_pid))
    });
    let agent_count = listed.len();
    listed.truncate(AGENT_LIMIT);
    McpReport {
        observation: "read_only_rss_sums_shared_pages_may_repeat",
        agent_count,
        omitted_agents: agent_count.saturating_sub(AGENT_LIMIT),
        agents: listed,
        by_kind,
        unattributed,
        reclaim: None,
        trees,
    }
}

// ---------------------------------------------------------------- reclaim

/// Per-agent activity read twice, a gap apart.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Activity {
    pub cpu_seconds: Option<f64>,
    /// Milliseconds since the controlling terminal was last read or written;
    /// `None` without a terminal or when it cannot be read.
    pub tty_idle_ms: Option<i64>,
}

pub(crate) trait Host {
    fn activity(&mut self, pids: &[i64]) -> BTreeMap<i64, Activity>;
    fn table(&mut self) -> Option<Vec<ProcRow>>;
    fn signal(&mut self, pid: i64, kill: bool) -> Result<(), std::io::Error>;
    fn pause(&mut self, duration: Duration);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    WouldTerminate,
    Terminated,
    Killed,
    ExitedAfterTerm,
    Gone,
    IdentityChanged,
    SignalFailed,
}

#[derive(Debug, serde::Serialize)]
struct ProcessOutcome {
    pid: i64,
    outcome: Outcome,
}

#[derive(Debug, serde::Serialize)]
struct UnitPlan {
    root_pid: i64,
    kind: &'static str,
    process_count: usize,
    rss_bytes: u64,
    processes: Vec<ProcessOutcome>,
}

#[derive(Debug, serde::Serialize)]
struct AgentPlan {
    agent_pid: i64,
    agent_kind: &'static str,
    eligible: bool,
    idle_ms: Option<i64>,
    /// Why the agent was kept; empty when eligible.
    reasons: Vec<&'static str>,
    units: Vec<UnitPlan>,
}

#[derive(Debug, Default, serde::Serialize)]
struct ReclaimTotals {
    agents_considered: usize,
    agents_eligible: usize,
    units: usize,
    processes: usize,
    rss_bytes: u64,
    terminated: usize,
    killed: usize,
    exited_after_term: usize,
    skipped_or_failed: usize,
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct Reclaim {
    mode: &'static str,
    idle_hours: u64,
    grace_seconds: u64,
    idle_signal: &'static str,
    restart_note: &'static str,
    agents: Vec<AgentPlan>,
    totals: ReclaimTotals,
}

const IDLE_SIGNAL: &str = "an agent is idle when its controlling terminal has seen no input or output for at least --idle-hours (smallest of that and any broker session idle time for the same agent), its CPU time did not advance across two samples a few seconds apart, and no broker session of it is active; an agent without a readable terminal and without a broker session has no idle evidence and is kept";
const RESTART_NOTE: &str = "not verified: neither Codex nor Claude Code is known to restart a stdio MCP server that exits mid-session, so an agent whose servers were reclaimed may need a restart (Codex has no MCP reload; Claude Code can reconnect through /mcp). Hence the default is report-only.";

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
fn judge(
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

fn identity_matches(row: &ProcRow, planned: &ProcRow) -> bool {
    row.started == planned.started && row.command == planned.command
}

fn apply(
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

// ---------------------------------------------------------------- system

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

pub(crate) struct SystemHost;

#[cfg(unix)]
fn tty_idle_ms(tty: &str) -> Option<i64> {
    use std::os::unix::fs::MetadataExt;
    if tty.is_empty() || tty == "??" || tty == "?" || tty.contains("..") {
        return None;
    }
    let metadata = std::fs::metadata(std::path::Path::new("/dev").join(tty)).ok()?;
    let last = metadata.atime().max(metadata.mtime());
    let now = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs(),
    )
    .ok()?;
    Some(now.saturating_sub(last).max(0).saturating_mul(1000))
}

#[cfg(not(unix))]
fn tty_idle_ms(_tty: &str) -> Option<i64> {
    None
}

impl Host for SystemHost {
    fn activity(&mut self, pids: &[i64]) -> BTreeMap<i64, Activity> {
        let mut out = BTreeMap::new();
        if pids.is_empty() {
            return out;
        }
        let list = pids
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let Ok(crate::bounded_output::LimitedOutput::Completed(output)) =
            crate::bounded_output::output_limited(
                std::process::Command::new(crate::system_programs::ps()).args([
                    "-ww",
                    "-p",
                    &list,
                    "-o",
                    "pid=,tty=,time=",
                ]),
                Duration::from_secs(2),
                1024 * 1024,
            )
        else {
            return out;
        };
        let text = String::from_utf8_lossy(&output.stdout);
        for line in text.lines() {
            let fields: Vec<_> = line.split_whitespace().collect();
            let [pid, tty, time] = fields[..] else {
                continue;
            };
            let Ok(pid) = pid.parse::<i64>() else {
                continue;
            };
            out.insert(
                pid,
                Activity {
                    cpu_seconds: parse_cpu_seconds(time),
                    tty_idle_ms: tty_idle_ms(tty),
                },
            );
        }
        out
    }

    fn table(&mut self) -> Option<Vec<ProcRow>> {
        crate::resource_pressure::capture_proc_rows()
    }

    #[cfg(unix)]
    fn signal(&mut self, pid: i64, kill: bool) -> Result<(), std::io::Error> {
        let pid = libc::pid_t::try_from(pid)
            .map_err(|_| std::io::Error::from_raw_os_error(libc::EINVAL))?;
        if pid <= 1 {
            return Err(std::io::Error::from_raw_os_error(libc::EINVAL));
        }
        let signal = if kill { libc::SIGKILL } else { libc::SIGTERM };
        // SAFETY: `pid` is one positive, exact process id that `apply`
        // re-verified against a fresh process table immediately before this
        // call; a positive pid addresses a single process, never a group.
        if unsafe { libc::kill(pid, signal) } == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }

    #[cfg(not(unix))]
    fn signal(&mut self, _pid: i64, _kill: bool) -> Result<(), std::io::Error> {
        Err(std::io::Error::other("signals are unsupported here"))
    }

    fn pause(&mut self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(pid: i64, ppid: i64, rss_kib: u64, command: &str) -> ProcRow {
        ProcRow {
            pid,
            ppid,
            rss_bytes: rss_kib * 1024,
            started: format!("start-{pid}"),
            command: command.into(),
        }
    }

    const CODEX: &str = "/v/node/lib/node_modules/@openai/codex/vendor/bin/codex -c notify=[]";
    const CLAUDE: &str = "/Users/x/.local/bin/claude --settings {}";

    fn table() -> Vec<ProcRow> {
        vec![
            row(1, 0, 1, "launchd"),
            row(10, 1, 100, CODEX),
            row(11, 10, 10, "/v/bin/codex-code-mode-host --listen"),
            row(12, 10, 20, "npm exec @playwright/mcp@latest"),
            row(13, 12, 30, "node /x/.bin/playwright-mcp"),
            row(
                14,
                13,
                400,
                "/c/Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing --headless",
            ),
            row(15, 14, 50, "Google Chrome for Testing Helper (Renderer)"),
            row(16, 10, 5, "/x/bin/mcp-mordor --env prod"),
            row(17, 10, 5, "/x/bin/mcp-mordor --env staging"),
            row(20, 1, 90, CLAUDE),
            row(21, 20, 7, "/x/google-mcp-server --stdio"),
            row(22, 20, 6, "node /x/chrome-devtools-mcp/build/index.js"),
            row(23, 20, 4, "/Applications/Chau7.app/chau7-mcp"),
            row(24, 20, 3, "uvx some-mcp-tool --flag"),
            row(25, 20, 2, "zsh -c rg mcp somefile"),
            row(26, 20, 1, "cargo test -p mcp-thing"),
            // Wrapped through a shell: owned, but not a direct child.
            row(27, 20, 1, "/bin/sh -c wrapper"),
            row(28, 27, 9, "node /x/foo-mcp-server/index.js"),
            // An MCP server and a browser nobody owns.
            row(30, 1, 8, "/x/bin/mcp-mordor --env prod"),
            row(31, 1, 70, "/p/ms-playwright/chromium-1/headless_shell --x"),
            row(
                32,
                1,
                60,
                "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            ),
        ]
    }

    #[test]
    fn classifies_by_command_line() {
        assert_eq!(
            classify_server("/x/bin/mcp-mordor --env prod"),
            Some(ServerKind::MordorMcp)
        );
        assert_eq!(
            classify_server("/x/google-mcp-server"),
            Some(ServerKind::GoogleMcpServer)
        );
        assert_eq!(
            classify_server("npm exec @playwright/mcp@latest"),
            Some(ServerKind::PlaywrightMcp)
        );
        assert_eq!(
            classify_server("node .bin/playwright-mcp"),
            Some(ServerKind::PlaywrightMcp)
        );
        assert_eq!(
            classify_server("node x/chrome-devtools-mcp/a.js"),
            Some(ServerKind::ChromeDevtoolsMcp)
        );
        assert_eq!(
            classify_server("/Applications/Chau7.app/chau7-mcp"),
            Some(ServerKind::Chau7)
        );
        assert_eq!(classify_server("uvx other-mcp"), Some(ServerKind::OtherMcp));
        for not_a_server in [
            CODEX,
            CLAUDE,
            "zsh -c rg mcp file",
            "rg mcp",
            "cargo test -p mcp-x",
            "/usr/bin/python3 /x/mcpython.py",
            "node /x/server.js",
        ] {
            assert_eq!(classify_server(not_a_server), None, "{not_a_server}");
        }
        assert_eq!(agent_kind(CODEX), Some("codex"));
        assert_eq!(agent_kind(CLAUDE), Some("claude"));
        assert_eq!(agent_kind("claude --chrome-native-host"), None);
        assert_eq!(
            agent_kind("node /a/@anthropic-ai/claude-code/cli.js"),
            Some("claude")
        );
        assert_eq!(agent_kind("/v/bin/codex-code-mode-host"), None);
        assert!(is_browser("/c/Google Chrome for Testing --headless"));
        assert!(is_browser("/p/chromium-1/headless_shell"));
        assert!(!is_browser("node server.js"));
    }

    #[test]
    fn attributes_trees_to_the_owning_agent_with_counts_and_rss() {
        let report = build(&table());
        let codex = report.agents.iter().find(|a| a.agent_pid == 10).unwrap();
        assert_eq!(codex.agent_kind, "codex");
        assert_eq!(codex.mcp_servers, 3);
        // npm exec + node + chrome + helper, plus two mordor servers.
        assert_eq!(codex.process_count, 6);
        assert_eq!(codex.rss_bytes, (20 + 30 + 400 + 50 + 5 + 5) * 1024);
        assert_eq!(codex.browser_process_count, 2);
        assert_eq!(codex.browser_rss_bytes, 450 * 1024);
        assert_eq!(codex.by_kind["mcp-mordor"].servers, 2);
        assert_eq!(codex.by_kind["playwright-mcp"].processes, 4);
        assert_eq!(codex.indirect_servers, 0);
        let claude = report.agents.iter().find(|a| a.agent_pid == 20).unwrap();
        assert_eq!(claude.mcp_servers, 5);
        assert_eq!(claude.indirect_servers, 1);
        assert!(claude.by_kind.contains_key("google-mcp-server"));
        assert!(claude.by_kind.contains_key("chrome-devtools-mcp"));
        assert!(claude.by_kind.contains_key("chau7"));
        assert!(claude.by_kind.contains_key("other-mcp"));
        // The shell and the cargo run are not servers.
        assert_eq!(claude.process_count, 5);
        assert_eq!(report.unattributed.mcp_servers, 1);
        assert_eq!(
            report.unattributed.by_kind["mcp-mordor"].rss_bytes,
            8 * 1024
        );
        // The user's own Chrome is not a tool browser; the headless one is.
        assert_eq!(report.unattributed.orphan_browser_processes, 1);
        assert_eq!(report.by_kind["mcp-mordor"].servers, 2);
        let json = serde_json::to_string(&report).unwrap();
        assert!(!json.contains("--env"), "{json}");
    }

    #[test]
    fn cycles_and_missing_parents_attribute_nothing() {
        let rows = vec![
            row(10, 11, 1, "/x/mcp-mordor"),
            row(11, 10, 1, "/x/mcp-mordor"),
            row(12, 999, 1, "/x/mcp-mordor"),
        ];
        let report = build(&rows);
        assert_eq!(report.agent_count, 0);
        // The orphan with a missing parent chain is unattributed, not owned.
        assert_eq!(report.unattributed.mcp_servers, 1);
    }

    #[test]
    fn cpu_time_formats_parse() {
        assert_eq!(parse_cpu_seconds("0:00.01"), Some(0.01));
        assert_eq!(parse_cpu_seconds("26:39.07"), Some(26.0 * 60.0 + 39.07));
        assert_eq!(parse_cpu_seconds("01:02:03"), Some(3723.0));
        assert_eq!(parse_cpu_seconds("1-00:00:01"), Some(86_401.0));
        assert_eq!(parse_cpu_seconds("junk"), None);
    }

    #[test]
    fn judge_requires_idle_evidence_quiet_cpu_and_no_active_session() {
        let quiet = Activity {
            cpu_seconds: Some(5.0),
            tty_idle_ms: Some(48 * 3_600_000),
        };
        let floor = 24 * 3_600_000;
        assert_eq!(
            judge(&quiet, &quiet, None, floor),
            (Some(48 * 3_600_000), vec![])
        );
        let busy = Activity {
            cpu_seconds: Some(5.5),
            ..quiet.clone()
        };
        assert_eq!(judge(&quiet, &busy, None, floor).1, ["cpu_advancing"]);
        let no_tty = Activity {
            tty_idle_ms: None,
            ..quiet.clone()
        };
        assert_eq!(judge(&no_tty, &no_tty, None, floor).1, ["no_idle_evidence"]);
        // A broker session supplies evidence a terminal cannot, and an active
        // one protects the agent even with an old terminal.
        let session = BrokerEvidence {
            active_owner: false,
            min_idle_ms: Some(30 * 3_600_000),
        };
        assert!(judge(&no_tty, &no_tty, Some(session), floor).1.is_empty());
        let active = BrokerEvidence {
            active_owner: true,
            ..session
        };
        assert_eq!(
            judge(&quiet, &quiet, Some(active), floor).1,
            ["active_broker_session"]
        );
        let recent = BrokerEvidence {
            min_idle_ms: Some(1000),
            active_owner: false,
        };
        assert_eq!(
            judge(&quiet, &quiet, Some(recent), floor).1,
            ["not_idle_long_enough"]
        );
        let unreadable = Activity::default();
        assert_eq!(
            judge(&unreadable, &unreadable, None, floor).1,
            ["no_idle_evidence", "cpu_unknown"]
        );
    }

    struct Fake {
        rows: Vec<ProcRow>,
        activity: BTreeMap<i64, Activity>,
        signals: Vec<(i64, bool)>,
        /// Pids that exit on SIGTERM.
        die_on_term: BTreeSet<i64>,
        pauses: Vec<Duration>,
    }

    impl Host for Fake {
        fn activity(&mut self, pids: &[i64]) -> BTreeMap<i64, Activity> {
            pids.iter()
                .filter_map(|pid| Some((*pid, self.activity.get(pid)?.clone())))
                .collect()
        }
        fn table(&mut self) -> Option<Vec<ProcRow>> {
            Some(self.rows.clone())
        }
        fn signal(&mut self, pid: i64, kill: bool) -> Result<(), std::io::Error> {
            self.signals.push((pid, kill));
            if kill || self.die_on_term.contains(&pid) {
                self.rows.retain(|row| row.pid != pid);
            }
            Ok(())
        }
        fn pause(&mut self, duration: Duration) {
            self.pauses.push(duration);
        }
    }

    fn idle_activity(pid_hours: &[(i64, i64)]) -> BTreeMap<i64, Activity> {
        pid_hours
            .iter()
            .map(|(pid, hours)| {
                (
                    *pid,
                    Activity {
                        cpu_seconds: Some(1.0),
                        tty_idle_ms: Some(hours * 3_600_000),
                    },
                )
            })
            .collect()
    }

    fn fake(activity: BTreeMap<i64, Activity>, die: &[i64]) -> Fake {
        Fake {
            rows: table(),
            activity,
            signals: Vec::new(),
            die_on_term: die.iter().copied().collect(),
            pauses: Vec::new(),
        }
    }

    #[test]
    fn dry_run_lists_what_would_stop_and_signals_nothing() {
        let mut report = build(&table());
        let mut host = fake(idle_activity(&[(10, 30), (20, 1)]), &[]);
        reclaim(
            &mut report,
            ReclaimOptions {
                idle_hours: 24,
                apply: false,
            },
            &BTreeMap::new(),
            &mut host,
        );
        assert!(host.signals.is_empty());
        let plan = report.reclaim.as_ref().unwrap();
        assert_eq!(plan.mode, "dry_run");
        let codex = plan.agents.iter().find(|a| a.agent_pid == 10).unwrap();
        assert!(codex.eligible && codex.reasons.is_empty());
        assert_eq!(codex.units.len(), 3);
        assert!(
            codex
                .units
                .iter()
                .flat_map(|u| &u.processes)
                .all(|p| p.outcome == Outcome::WouldTerminate)
        );
        let claude = plan.agents.iter().find(|a| a.agent_pid == 20).unwrap();
        assert!(!claude.eligible);
        assert_eq!(claude.reasons, ["not_idle_long_enough"]);
        assert_eq!(plan.totals.agents_eligible, 1);
        assert_eq!(plan.totals.processes, 6);
        assert!(plan.restart_note.contains("not verified"));
    }

    #[test]
    fn apply_terminates_exact_tree_pids_children_first_and_kills_stragglers_never_the_agent() {
        let mut report = build(&table());
        // Only the playwright node (13) ignores SIGTERM.
        let mut host = fake(
            idle_activity(&[(10, 30), (20, 30)]),
            &[12, 14, 15, 16, 17, 21, 22, 23, 24],
        );
        let mut busy_claude = host.activity.clone();
        busy_claude.insert(
            20,
            Activity {
                cpu_seconds: Some(1.0),
                tty_idle_ms: None,
            },
        );
        // Claude keeps no terminal evidence: kept. Codex is reclaimed.
        host.activity = busy_claude;
        reclaim(
            &mut report,
            ReclaimOptions {
                idle_hours: 24,
                apply: true,
            },
            &BTreeMap::new(),
            &mut host,
        );
        let signalled: BTreeSet<i64> = host.signals.iter().map(|(pid, _)| *pid).collect();
        // Exactly the codex trees: 12-15, 16, 17. Never 10, 11, nor claude's.
        assert_eq!(signalled, BTreeSet::from([12, 13, 14, 15, 16, 17]));
        assert!(!signalled.contains(&10) && !signalled.contains(&11));
        // The deepest process of the playwright tree is signalled before its root.
        let order: Vec<i64> = host
            .signals
            .iter()
            .filter(|(_, kill)| !kill)
            .map(|(p, _)| *p)
            .collect();
        let at = |pid: i64| order.iter().position(|p| *p == pid).unwrap();
        assert!(at(15) < at(14) && at(14) < at(13) && at(13) < at(12));
        // 13 survived SIGTERM and was SIGKILLed after the grace period.
        assert_eq!(
            host.signals
                .iter()
                .filter(|(_, kill)| *kill)
                .collect::<Vec<_>>(),
            [&(13, true)]
        );
        assert_eq!(host.pauses, [SAMPLE_GAP, GRACE]);
        let plan = report.reclaim.as_ref().unwrap();
        assert_eq!(plan.totals.killed, 1);
        assert_eq!(plan.totals.exited_after_term, 5);
        assert_eq!(plan.totals.terminated, 0);
        let claude = plan.agents.iter().find(|a| a.agent_pid == 20).unwrap();
        assert!(!claude.eligible && claude.reasons == ["no_idle_evidence"]);
    }

    #[test]
    fn a_reused_pid_or_moved_parent_is_not_signalled() {
        let mut report = build(&table());
        let mut host = fake(idle_activity(&[(10, 30)]), &[]);
        // Between the plan and the signal, pid 16 became a different program
        // and pid 17 was adopted by another parent.
        for row in &mut host.rows {
            if row.pid == 16 {
                row.started = "later".into();
            }
            if row.pid == 17 {
                row.ppid = 1;
            }
        }
        reclaim(
            &mut report,
            ReclaimOptions {
                idle_hours: 24,
                apply: true,
            },
            &BTreeMap::new(),
            &mut host,
        );
        let signalled: BTreeSet<i64> = host.signals.iter().map(|(pid, _)| *pid).collect();
        assert!(
            !signalled.contains(&16) && !signalled.contains(&17),
            "{signalled:?}"
        );
        assert!(signalled.contains(&12));
        let plan = report.reclaim.as_ref().unwrap();
        assert!(plan.totals.skipped_or_failed >= 2);
    }

    #[test]
    fn indirect_and_unattributed_servers_are_never_reclaim_units() {
        let mut report = build(&table());
        let mut host = fake(idle_activity(&[(20, 30)]), &[]);
        reclaim(
            &mut report,
            ReclaimOptions {
                idle_hours: 1,
                apply: true,
            },
            &BTreeMap::new(),
            &mut host,
        );
        let signalled: BTreeSet<i64> = host.signals.iter().map(|(pid, _)| *pid).collect();
        for never in [27, 28, 30, 31, 32, 20, 25, 26] {
            assert!(!signalled.contains(&never), "{never} was signalled");
        }
        assert!(signalled.contains(&21));
    }
}
