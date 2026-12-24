//! Building the report from a process listing.

use super::*;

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
