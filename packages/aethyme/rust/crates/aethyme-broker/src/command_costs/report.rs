//! Recorded commands, summed up by name.

use super::words::median;
use super::{CommandCost, advice, log, place};
use std::collections::BTreeMap;

/// All runs of one command in one repository.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct CommandSummary {
    pub(crate) command: String,
    pub(crate) repository: Option<String>,
    pub(crate) runs: usize,
    pub(crate) queued_runs: usize,
    pub(crate) usual_peak_mib: u64,
    pub(crate) highest_peak_mib: u64,
    pub(crate) usual_cpu_ms: u64,
    pub(crate) total_cpu_ms: u64,
    pub(crate) usual_wall_ms: u64,
    pub(crate) last_ended_ms: i64,
    /// The largest process of the last run.
    pub(crate) largest: String,
    pub(crate) suggestions: Vec<String>,
}

/// The commands of the last `days` (0 for all), highest peak first. Only this
/// repository's unless `everywhere`; only names containing `filter`.
pub(crate) fn report(days: i64, everywhere: bool, filter: Option<&str>) -> Vec<CommandSummary> {
    let Some(directory) = crate::host_state::default_host_state_dir() else {
        return Vec::new();
    };
    let since = match days {
        0 => 0,
        days => crate::clock::epoch_ms().saturating_sub(days.saturating_mul(86_400_000)),
    };
    let here = std::env::current_dir()
        .ok()
        .and_then(|path| place::repository(&path))
        .map(|path| path.to_string_lossy().into_owned());
    let runs = log::load::<CommandCost>(&directory, log::COSTS)
        .into_iter()
        .filter(|run| run.ended_ms >= since)
        .filter(|run| everywhere || (here.is_some() && run.repository == here))
        .filter(|run| filter.is_none_or(|text| run.command.contains(text)))
        .collect();
    summarise(runs, crate::memory_guard::host_memory_mib().unwrap_or(0))
}

pub(super) fn summarise(runs: Vec<CommandCost>, host_mib: u64) -> Vec<CommandSummary> {
    let mut groups: BTreeMap<(Option<String>, String), Vec<CommandCost>> = BTreeMap::new();
    for run in runs {
        groups
            .entry((run.repository.clone(), run.command.clone()))
            .or_default()
            .push(run);
    }
    let mut found: Vec<CommandSummary> = groups
        .into_iter()
        .filter_map(|((repository, command), runs)| {
            let (last, earlier) = runs.split_last()?;
            let of = |value: fn(&CommandCost) -> u64| runs.iter().map(value).collect::<Vec<_>>();
            Some(CommandSummary {
                command,
                repository,
                runs: runs.len(),
                queued_runs: runs.iter().filter(|run| run.queued).count(),
                usual_peak_mib: median(of(|run| run.peak_mib)),
                highest_peak_mib: of(|run| run.peak_mib).into_iter().max()?,
                usual_cpu_ms: median(of(|run| run.cpu_ms)),
                total_cpu_ms: of(|run| run.cpu_ms).into_iter().sum(),
                usual_wall_ms: median(of(|run| run.wall_ms)),
                last_ended_ms: last.ended_ms,
                largest: last.largest.clone(),
                suggestions: advice::suggestions(last, earlier, host_mib),
            })
        })
        .collect();
    found.sort_by_key(|row| std::cmp::Reverse((row.highest_peak_mib, row.total_cpu_ms)));
    found
}
