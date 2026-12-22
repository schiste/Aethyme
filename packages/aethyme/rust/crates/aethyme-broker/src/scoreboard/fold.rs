use super::*;

pub(crate) fn summarize_rows(
    rows: impl Iterator<Item = serde_json::Map<String, serde_json::Value>>,
    mut observe: impl FnMut(&serde_json::Map<String, serde_json::Value>),
) -> serde_json::Value {
    let mut releases: BTreeMap<String, ReleaseTotals> = BTreeMap::new();
    for row in rows {
        observe(&row);
        let version = row
            .get("aethyme_version")
            .and_then(|version| version.as_str())
            .unwrap_or(UNVERSIONED);
        let release = releases.entry(version.to_string()).or_default();
        if let Some(ts) = row.get("ts").and_then(|ts| ts.as_i64()) {
            release.first_ts = Some(release.first_ts.map_or(ts, |first| first.min(ts)));
            release.last_ts = Some(release.last_ts.map_or(ts, |last| last.max(ts)));
        }
        let command = row
            .get("command")
            .and_then(|command| command.as_str())
            .unwrap_or("?");
        release.sessions.observe(command, &row);
        let totals = release.commands.entry(command.to_string()).or_default();
        totals.durations_ms.push(
            row.get("duration_ms")
                .and_then(|duration| duration.as_u64())
                .unwrap_or(0),
        );
        let exit = row.get("exit").and_then(|exit| exit.as_u64()).unwrap_or(0);
        *totals.exit_classes.entry(exit_class(exit)).or_default() += 1;
        if let Some(phases) = row.get("phase_timings_ms").and_then(|p| p.as_object()) {
            for (phase, elapsed) in phases {
                *totals.phase_ms.entry(phase.clone()).or_default() += elapsed.as_u64().unwrap_or(0);
            }
        }
    }

    let mut releases: Vec<(String, ReleaseTotals)> = releases.into_iter().collect();
    releases.sort_by_key(|(_, release)| release.first_ts.unwrap_or(i64::MAX));
    serde_json::Value::Array(
        releases
            .into_iter()
            .map(|(version, release)| release_json(&version, release))
            .collect(),
    )
}
