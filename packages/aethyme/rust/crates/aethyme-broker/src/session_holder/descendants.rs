//! Everything a process started.

use super::*;

impl ProcessTable {
    /// `pid` and every process under it, `pid` first.
    pub(crate) fn with_descendants(&self, pid: i64) -> Vec<AgentProcess> {
        let mut children: HashMap<i64, Vec<i64>> = HashMap::new();
        for (child, row) in &self.rows {
            children.entry(row.ppid).or_default().push(*child);
        }
        let mut found = Vec::new();
        let mut next = vec![pid];
        while let Some(pid) = next.pop() {
            found.extend(self.process(pid));
            // Taken out, so a malformed table cannot loop.
            next.extend(children.remove(&pid).unwrap_or_default());
        }
        found
    }
}
