//! Agents and ancestry in a snapshot.

use super::*;

impl ProcessTable {
    /// Every process whose command line satisfies `predicate`, with that
    /// command line, in pid order.
    pub(crate) fn processes_matching(
        &self,
        predicate: impl Fn(&str) -> bool,
    ) -> Vec<(i64, String)> {
        let mut found: Vec<(i64, String)> = self
            .rows
            .iter()
            .filter_map(|(pid, row)| {
                let args = row.args(*pid);
                predicate(args).then(|| (*pid, args.to_owned()))
            })
            .collect();
        found.sort_unstable_by_key(|(pid, _)| *pid);
        found
    }

    /// Every process that is itself an agent runtime.
    pub fn agent_pids(&self) -> Vec<i64> {
        let mut pids: Vec<i64> = self
            .rows
            .iter()
            .filter(|(pid, row)| is_agent_runtime(row.args(**pid)))
            .map(|(pid, _)| *pid)
            .collect();
        pids.sort_unstable();
        pids
    }

    /// The agent runtime `pid` runs under: its nearest ancestor (itself
    /// included) that is an agent runtime, extended upward while that
    /// process's direct parent is one too. One agent can be several such
    /// processes -- Codex runs as a `node .../codex` wrapper around a native
    /// `codex-*` child -- and they must not read as two agents. Only a direct
    /// chain merges: a `codex` started from a `claude` shell is its own agent.
    pub fn agent_root(&self, pid: i64) -> Option<AgentProcess> {
        let mut current = pid;
        // A cycle cannot occur in a real table; the bounds keep a malformed
        // snapshot from looping.
        let mut found = false;
        for _ in 0..64 {
            let row = self.rows.get(&current)?;
            if is_agent_runtime(row.args(current)) {
                found = true;
                break;
            }
            if row.ppid <= 1 || row.ppid == current {
                return None;
            }
            current = row.ppid;
        }
        if !found {
            return None;
        }
        for _ in 0..64 {
            let ppid = self.rows.get(&current)?.ppid;
            match self.rows.get(&ppid) {
                Some(parent) if ppid != current && is_agent_runtime(parent.args(ppid)) => {
                    current = ppid;
                }
                _ => break,
            }
        }
        self.process(current)
    }

    /// The caller's process ancestry up to its agent runtime root. Full command
    /// lines stay in memory only; callers that persist this chain must redact
    /// each row with `operation_agent_identity`.
    pub fn lineage_to_agent_root(&self, pid: i64) -> Option<Vec<AgentProcess>> {
        let root = self.agent_root(pid)?;
        let mut lineage = Vec::new();
        let mut current = pid;
        for _ in 0..64 {
            lineage.push(self.process(current)?);
            if current == root.pid {
                return Some(lineage);
            }
            let parent = self.rows.get(&current)?.ppid;
            if parent <= 1 || parent == current {
                return None;
            }
            current = parent;
        }
        None
    }
}
