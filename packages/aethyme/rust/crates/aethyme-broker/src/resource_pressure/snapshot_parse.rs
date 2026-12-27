//! Reading the process table.

use super::*;

impl MemorySnapshot {
    pub(super) fn parse(text: &str) -> Option<Self> {
        let mut rows = BTreeMap::new();
        let mut identities = String::new();
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            let fields: Vec<_> = line.split_whitespace().collect();
            if fields.len() < 8 || rows.len() >= PROCESS_LIMIT {
                return None;
            }
            let pid = fields[0].parse::<i64>().ok().filter(|pid| *pid > 0)?;
            let ppid = fields[1].parse::<i64>().ok().filter(|pid| *pid >= 0)?;
            let rss = fields[2].parse::<u64>().ok()?.checked_mul(1024)?;
            if rows.insert(pid, (ppid, rss)).is_some() {
                return None;
            }
            identities.push_str(&format!(
                "{} {} {}\n",
                fields[0],
                fields[1],
                fields[3..].join(" ")
            ));
        }
        if rows.is_empty() {
            return None;
        }
        Some(Self {
            identities: ProcessTable::parse(&identities),
            rows,
            footprints: None,
        })
    }

    pub(super) fn proc_rows(&self) -> Vec<ProcRow> {
        self.rows
            .iter()
            .filter_map(|(&pid, &(ppid, rss_bytes))| {
                let identity = self.identities.process(pid)?;
                Some(ProcRow {
                    pid,
                    ppid,
                    rss_bytes,
                    started: identity.started,
                    command: identity.command,
                })
            })
            .collect()
    }

    pub(super) fn capture() -> Option<Self> {
        let mut snapshot = Self::capture_rows()?;
        snapshot.footprints = physical_footprints(snapshot.rows.keys().copied());
        Some(snapshot)
    }

    pub(super) fn capture_rows() -> Option<Self> {
        let output = crate::bounded_output::output_limited(
            Command::new(crate::system_programs::ps()).args([
                "-A",
                "-ww",
                "-o",
                "pid=,ppid=,rss=,lstart=,args=",
            ]),
            Duration::from_secs(2),
            4 * 1024 * 1024,
        )
        .ok()?;
        let crate::bounded_output::LimitedOutput::Completed(output) = output else {
            return None;
        };
        if !output.status.success() {
            return None;
        }
        Self::parse(std::str::from_utf8(&output.stdout).ok()?)
    }
}
