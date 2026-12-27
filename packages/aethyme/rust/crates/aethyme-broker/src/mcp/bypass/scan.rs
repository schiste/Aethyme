use super::*;

/// Take one snapshot and count. Never claims "none" without a snapshot.
pub fn scan(set: &MatchSet, host: Option<&Path>, budget: Duration) -> BypassReport {
    let started = Instant::now();
    let mut phases = BTreeMap::new();
    if set.is_empty() {
        phases.insert("total", elapsed_ms(started));
        return BypassReport {
            state: "complete",
            reason: None,
            source: SOURCE,
            processes_scanned: 0,
            unreadable: 0,
            entries: Vec::new(),
            phases_ms: phases,
            note: NOTE,
        };
    }
    let (processes, unreadable_unmatched) = match snapshot(set, started + budget) {
        Ok(snapshot) => snapshot,
        Err(reason) => {
            phases.insert("snapshot", elapsed_ms(started));
            return BypassReport::inconclusive(reason, phases);
        }
    };
    phases.insert("snapshot", elapsed_ms(started));
    if processes.is_empty() {
        return BypassReport::inconclusive("no process was listed".into(), phases);
    }
    let phase = Instant::now();
    let remembered = remembered_commands(set, host);
    let entries = count(set, &processes, &remembered, i64::from(std::process::id()));
    phases.insert("match", elapsed_ms(phase));
    phases.insert("total", elapsed_ms(started));
    let unreadable =
        unreadable_unmatched + entries.iter().map(|entry| entry.unreadable).sum::<usize>();
    BypassReport {
        state: if unreadable == 0 {
            "complete"
        } else {
            "inconclusive"
        },
        reason: (unreadable > 0).then(|| {
            format!("{unreadable} process(es) could not be read; they are not counted as bypass")
        }),
        source: SOURCE,
        processes_scanned: processes.len(),
        unreadable,
        entries,
        phases_ms: phases,
        note: NOTE,
    }
}

/// Record a scan in `events.jsonl` (counts and timings only).
pub fn record(host: &Path, report: &BypassReport) {
    let mut phases: BTreeMap<String, u64> = report
        .phases_ms
        .iter()
        .map(|(name, value)| ((*name).to_string(), *value))
        .collect();
    phases.insert("bypassing".into(), report.total() as u64);
    phases.insert(
        "via_connect".into(),
        report
            .entries
            .iter()
            .map(|entry| entry.via_connect as u64)
            .sum(),
    );
    phases.insert(
        "fallback".into(),
        report
            .entries
            .iter()
            .map(|entry| entry.fallback as u64)
            .sum(),
    );
    crate::warn_unrecorded(
        "record the MCP bypass event",
        telemetry::append(
            host,
            &Event {
                at_ms: telemetry::now_ms(),
                command: "bypass".into(),
                name: "bypass".into(),
                outcome: report.state.into(),
                reason: None,
                copy: None,
                key: None,
                phases_ms: phases,
                shadowed: false,
                fallback: false,
                warnings: Vec::new(),
            },
        ),
    );
}
