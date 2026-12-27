use super::*;

/// Count the matching processes of a snapshot. `remembered` maps an entry
/// name to the command line `connect` last exec'd for it.
pub fn count(
    set: &MatchSet,
    processes: &[Process],
    remembered: &BTreeMap<String, String>,
    own_pid: i64,
) -> Vec<EntryCount> {
    let by_pid: BTreeMap<i64, &Process> = processes
        .iter()
        .map(|process| (process.pid, process))
        .collect();
    let started_by_aethyme = |process: &Process| {
        let mut current = by_pid.get(&process.ppid).copied();
        for _ in 0..MAX_ANCESTORS {
            let Some(ancestor) = current else {
                return false;
            };
            if is_aethyme_starter(&ancestor.argv) || ancestor.marker == Some(Marker::Connect) {
                return true;
            }
            if ancestor.ppid == ancestor.pid {
                return false;
            }
            current = by_pid.get(&ancestor.ppid).copied();
        }
        false
    };
    let mut counts: BTreeMap<String, EntryCount> = set
        .entries
        .iter()
        .map(|entry| {
            (
                entry.name.clone(),
                EntryCount {
                    name: entry.name.clone(),
                    ..EntryCount::default()
                },
            )
        })
        .collect();
    for process in processes {
        if process.pid == own_pid {
            continue;
        }
        let Some(found) = set.managed_match(&process.argv) else {
            continue;
        };
        let Some(entry) = counts.get_mut(&found.name) else {
            continue;
        };
        if !process.readable {
            entry.unreadable += 1;
            continue;
        }
        let remembered_resolution = remembered.get(&found.name).map(String::as_str)
            == Some(process.argv.join(" ").as_str());
        match process.marker {
            Some(Marker::Connect) => entry.via_connect += 1,
            Some(Marker::Fallback) => entry.fallback += 1,
            None if remembered_resolution || started_by_aethyme(process) => {
                entry.via_connect += 1;
            }
            None => {
                entry.processes += 1;
                *entry.matched.entry(found.matched).or_default() += 1;
            }
        }
    }
    counts.into_values().collect()
}

/// The command lines `connect` last exec'd, per managed entry.
pub(super) fn remembered_commands(set: &MatchSet, host: Option<&Path>) -> BTreeMap<String, String> {
    let Some(host) = host else {
        return BTreeMap::new();
    };
    set.entries
        .iter()
        .filter_map(|entry| {
            let path = telemetry::remembered_path(host, &format!("host-{}", entry.name));
            let remembered: Remembered =
                serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
            Some((entry.name.clone(), remembered.argv.join(" ")))
        })
        .collect()
}
