//! The process table and walking its parent links.

use super::*;

pub(super) struct Table<'a> {
    pub(super) rows: HashMap<i64, &'a ProcRow>,
    pub(super) children: HashMap<i64, Vec<i64>>,
}

impl<'a> Table<'a> {
    pub(super) fn new(rows: &'a [ProcRow]) -> Self {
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
    pub(super) fn ancestors(&self, pid: i64) -> Option<Vec<i64>> {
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
    pub(super) fn subtree(&self, pid: i64) -> Vec<i64> {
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
}
