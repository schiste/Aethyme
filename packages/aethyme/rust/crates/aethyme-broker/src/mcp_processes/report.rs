//! The shape of the MCP process report.

use super::*;

impl<'a> Table<'a> {
    pub(super) fn depth(&self, pid: i64) -> usize {
        self.ancestors(pid).map_or(0, |chain| chain.len())
    }
}

#[derive(Debug, Default, Clone, serde::Serialize)]
pub(crate) struct KindTotals {
    pub(super) servers: usize,
    pub(super) processes: usize,
    pub(super) rss_bytes: u64,
    pub(super) browser_processes: usize,
    pub(super) browser_rss_bytes: u64,
}

impl KindTotals {
    pub(super) fn add_tree(&mut self, tree: &Tree) {
        self.servers += 1;
        self.processes += tree.pids.len();
        self.rss_bytes += tree.rss_bytes;
        self.browser_processes += tree.browser_processes;
        self.browser_rss_bytes += tree.browser_rss_bytes;
    }
}

/// One classified server root and everything below it.
#[derive(Debug, Clone)]
pub(super) struct Tree {
    pub(super) kind: ServerKind,
    pub(super) root: ProcRow,
    pub(super) pids: Vec<i64>,
    pub(super) rss_bytes: u64,
    pub(super) browser_processes: usize,
    pub(super) browser_rss_bytes: u64,
    /// The root's parent is the owning agent itself.
    pub(super) direct: bool,
}

#[derive(Debug, serde::Serialize)]
pub(super) struct AgentMcp {
    pub(super) agent_pid: i64,
    pub(super) agent_kind: &'static str,
    pub(super) mcp_servers: usize,
    pub(super) process_count: usize,
    pub(super) rss_bytes: u64,
    pub(super) browser_process_count: usize,
    pub(super) browser_rss_bytes: u64,
    pub(super) by_kind: BTreeMap<&'static str, KindTotals>,
    /// Servers whose parent is not the agent itself (launched through a
    /// wrapper); counted above, never reclaimed.
    pub(super) indirect_servers: usize,
}

#[derive(Debug, Default, serde::Serialize)]
pub(super) struct Unattributed {
    pub(super) mcp_servers: usize,
    pub(super) by_kind: BTreeMap<&'static str, KindTotals>,
    pub(super) orphan_browser_processes: usize,
    pub(super) orphan_browser_rss_bytes: u64,
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct McpReport {
    pub(super) observation: &'static str,
    pub(super) agent_count: usize,
    pub(super) omitted_agents: usize,
    pub(super) agents: Vec<AgentMcp>,
    pub(super) by_kind: BTreeMap<&'static str, KindTotals>,
    pub(super) unattributed: Unattributed,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) reclaim: Option<Reclaim>,
    #[serde(skip)]
    pub(super) trees: BTreeMap<i64, Vec<Tree>>,
}

/// What the broker knows about a recorded agent holder pid.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct BrokerEvidence {
    /// An owner of this holder is not inactive.
    pub active_owner: bool,
    /// Smallest idle time over the holder's owners.
    pub min_idle_ms: Option<i64>,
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
