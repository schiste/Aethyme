//! Container memory and CPU statistics.

use super::{ContainerStats, STATS_BUDGET, parse_mem_usage};
use crate::environments::engine::resolve;
use crate::environments::spec::Engine;

pub fn container_stats(engine: Engine, ids: &[String]) -> ContainerStats {
    let mut stats = ContainerStats::new();
    if ids.is_empty() {
        return stats;
    }
    let Ok(cli) = resolve(Some(engine)) else {
        return stats;
    };
    let mut args: Vec<&str> = vec![
        "stats",
        "--no-stream",
        "--format",
        "{{.ID}}\t{{.MemUsage}}\t{{.CPUPerc}}",
    ];
    args.extend(ids.iter().map(String::as_str));
    let Ok(out) = cli.run_within(&args, std::path::Path::new("/"), STATS_BUDGET) else {
        return stats;
    };
    for line in out.lines() {
        let mut fields = line.split('\t');
        let (Some(id), Some(memory), Some(percent)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let (Some(bytes), Ok(cpu)) = (
            parse_mem_usage(memory),
            percent.trim().trim_end_matches('%').parse::<f64>(),
        ) else {
            continue;
        };
        stats.insert(id.trim().to_string(), (bytes, cpu));
    }
    stats
}

pub(super) fn engine_memory(stats: &ContainerStats, ids: &[String]) -> Option<(u64, f64)> {
    let mut bytes = 0u64;
    let mut cpu = 0f64;
    for id in ids {
        // `stats` prints short ids; identities may record full ones.
        let (b, c) = stats
            .iter()
            .find(|(short, _)| id.starts_with(short.as_str()) || short.starts_with(id.as_str()))
            .map(|(_, v)| *v)?;
        bytes = bytes.checked_add(b)?;
        cpu += c;
    }
    (!ids.is_empty()).then_some((bytes, cpu))
}
