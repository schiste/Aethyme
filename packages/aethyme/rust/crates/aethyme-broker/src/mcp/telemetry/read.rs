use super::*;

/// Every readable event, oldest first. Unparsable lines are skipped.
pub fn read_events(directory: &Path) -> Vec<Event> {
    std::fs::read_to_string(directory.join(EVENTS_FILE))
        .map(|text| {
            text.lines()
                .filter_map(|line| serde_json::from_str(line).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// Counters per entry name.
pub fn summarize(events: &[Event]) -> BTreeMap<String, Counters> {
    let mut summary: BTreeMap<String, Counters> = BTreeMap::new();
    let mut resolve_times: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    for event in events {
        let counters = summary.entry(event.name.clone()).or_default();
        counters.events += 1;
        *counters.outcomes.entry(event.outcome.clone()).or_default() += 1;
        if event.outcome == "exec_failed" {
            // Recorded after an `exec` event of the same attempt: undo it.
            if let Some(execs) = counters.outcomes.get_mut("exec") {
                *execs = execs.saturating_sub(1);
            }
            counters.events = counters.events.saturating_sub(1);
            if event.fallback {
                *counters.outcomes.entry("fallback".into()).or_default() += 1;
            }
        }
        if event.shadowed {
            counters.shadowed_repository_entries += 1;
        }
        for warning in &event.warnings {
            *counters.warnings.entry(warning.clone()).or_default() += 1;
        }
        if let Some(reason) = &event.reason {
            *counters.failure_reasons.entry(reason.clone()).or_default() += 1;
        }
        counters.last_at_ms = Some(event.at_ms);
        if event.copy.is_some() {
            counters.last_copy.clone_from(&event.copy);
        }
        if event.key.is_some() {
            counters.last_key.clone_from(&event.key);
        }
        if let Some(milliseconds) = event.phases_ms.get("resolve") {
            resolve_times
                .entry(event.name.clone())
                .or_default()
                .push(*milliseconds);
        }
    }
    for (name, mut times) in resolve_times {
        times.sort_unstable();
        if let Some(counters) = summary.get_mut(&name) {
            counters.resolve_ms_p50 = times.get(times.len() / 2).copied();
            counters.resolve_ms_max = times.last().copied();
        }
    }
    summary
}
