//! What could make a command cheaper, from what was measured.

use super::CommandCost;
use super::words::{median, memory, time};

/// Programs whose memory depends on the code they build, not on how a script
/// uses them.
const COMPILERS: &[&str] = &[
    "rustc",
    "clang",
    "clang++",
    "cc1",
    "cc1plus",
    "ld",
    "lld",
    "swift-frontend",
    "node tsc",
    "tsc",
];

/// Suggestions for `cost`, most useful first. `earlier` holds runs of the same
/// command in the same repository, oldest first.
pub(super) fn suggestions(
    cost: &CommandCost,
    earlier: &[CommandCost],
    host_mib: u64,
) -> Vec<String> {
    let mut found = Vec::new();
    let host_mib = host_mib.max(1);
    let usual = median(earlier.iter().map(|run| run.peak_mib).collect());
    if earlier.len() >= 4 && usual >= 256 && cost.peak_mib * 2 >= usual * 3 {
        found.push(format!(
            "Its memory grew: earlier runs peaked near {}. Check what changed.",
            memory(usual)
        ));
    }
    if cost.peak_mib >= 1024 {
        if COMPILERS.contains(&cost.largest.as_str()) {
            found.push(format!(
                "A compiler ({}) uses the most: build only the part you changed, or run fewer \
                 build jobs at once.",
                cost.largest
            ));
        } else if cost.largest_mib * 10 >= cost.peak_mib * 7 {
            found.push(format!(
                "One process ({}) holds most of the memory: work through the data in parts \
                 instead of keeping all of it.",
                cost.largest
            ));
        } else if cost.processes >= 4 {
            found.push(format!(
                "Up to {} processes share the memory: fewer workers would lower it.",
                cost.processes
            ));
        }
    }
    // The shared pool has 6 units for the whole computer.
    let units = (cost.peak_mib * 6).div_ceil(host_mib).clamp(2, 6);
    if cost.queued && units > 2 {
        found.push(format!(
            "Its memory is worth {units} of the 6 slots of the shared queue: ask for that many \
             (--units {units}), or other work starts beside it that does not fit."
        ));
    } else if cost.peak_mib * 8 >= host_mib && !cost.queued {
        found.push(format!(
            "Run it in the shared queue: aethyme broker advanced resources run --units {units} \
             --wait 30m -- <command>"
        ));
    }
    let day: Vec<&CommandCost> = earlier
        .iter()
        .filter(|run| run.ended_ms > cost.ended_ms - 86_400_000)
        .collect();
    let spent = cost.cpu_ms + day.iter().map(|run| run.cpu_ms).sum::<u64>();
    if day.len() >= 5 && spent >= 600_000 {
        found.push(format!(
            "It ran {} times in a day for {} of processor time: run only the part a change \
             affects, or keep its result.",
            day.len() + 1,
            time(spent)
        ));
    }
    found
}
