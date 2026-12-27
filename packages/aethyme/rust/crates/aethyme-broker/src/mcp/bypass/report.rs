use super::*;

impl BypassReport {
    pub fn total(&self) -> usize {
        self.entries.iter().map(|entry| entry.processes).sum()
    }

    pub(super) fn inconclusive(reason: String, phases_ms: BTreeMap<&'static str, u64>) -> Self {
        Self {
            state: "inconclusive",
            reason: Some(reason),
            source: SOURCE,
            processes_scanned: 0,
            unreadable: 0,
            entries: Vec::new(),
            phases_ms,
            note: NOTE,
        }
    }
}

pub(super) fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}
