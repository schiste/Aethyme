//! Reading a complete Vitest failure report.

use super::*;

/// Whether the log ends with a complete, consistent vitest summary that
/// reports failing tests, with no environment text after it. An unreadable or
/// oversized log, and anything partial, contradictory or ambiguous, is `false`.
pub(in super::super) fn complete_failure(log_path: &Path) -> bool {
    use std::io::Read;

    let Ok(file) = std::fs::File::open(log_path) else {
        return false;
    };
    let mut bytes = Vec::new();
    if file
        .take(super::super::bounded_log::MAX_LOG_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 > super::super::bounded_log::MAX_LOG_BYTES
    {
        return false;
    }
    // A truncated log can be cut inside a character, so decode lossily. The
    // summary lines themselves are ASCII and must match exactly.
    failure_report(&String::from_utf8_lossy(&bytes))
}

pub(super) fn failure_report(log: &str) -> bool {
    let plain = strip_csi(log);
    let lines: Vec<&str> = plain.lines().map(str::trim_end).collect();

    // Each run prints a banner and then its summary. A nested run (a test that
    // runs vitest) closes inside its parent, so banners and summaries balance
    // like brackets. An open banner means some run, possibly the outer one,
    // never reported; a summary without a banner cannot be attributed.
    let mut open_runs = 0_usize;
    let mut last = None;
    let mut previous = None;
    for (index, line) in lines.iter().enumerate() {
        if is_run_banner(line) {
            open_runs += 1;
        } else if line.trim_start().starts_with("Test Files  ") {
            let Some(remaining) = open_runs.checked_sub(1) else {
                return false;
            };
            open_runs = remaining;
            previous = last.replace(index);
        } else if open_runs == 0 && has_environment_text(line) {
            // Setup before or between runs, or a later command. A truncation
            // footer outside every run also lands here.
            return false;
        }
    }
    let Some(last) = last.filter(|_| open_runs == 0) else {
        return false;
    };

    // The block of failed suites and tests this run printed before its
    // summary. Its first error must be numbered 1: a truncated log may have
    // lost an earlier heading, and then nothing shows what failed there. A log
    // that lost the whole block has no heading, and keeps today's result too.
    let this_run = previous.map_or(0, |previous| previous + 1);
    let Some(block) = (this_run..last).find(|index| is_failed_heading(lines[*index])) else {
        return false;
    };
    if lines[block..last]
        .iter()
        .find_map(|line| error_number(line))
        != Some(1)
    {
        return false;
    }
    // From the first failed heading of any run, so a nested or an earlier
    // run's failed block counts as well.
    let first_block = lines[..=block]
        .iter()
        .position(|line| is_failed_heading(line))
        .unwrap_or(block);
    if lines[first_block..last]
        .iter()
        .any(|line| has_environment_text(line))
    {
        return false;
    }

    // The lines vitest prints together. Anything between them, including an
    // `Errors` line for errors outside tests, leaves today's result.
    let [files, tests, start, duration, after @ ..] = &lines[last..] else {
        return false;
    };
    files.strip_prefix(" Test Files  ").is_some_and(failed_counts)
        && tests.strip_prefix("      Tests  ").is_some_and(failed_counts)
        && start
            .strip_prefix("   Start at  ")
            .is_some_and(starts_with_digit)
        && duration
            .strip_prefix("   Duration  ")
            .is_some_and(starts_with_digit)
        // A later runner's summary or start under a prefix: this summary is
        // not the last word.
        && !after.iter().any(|line| {
            line.contains("Test Files") || line.contains("RUN  v")
        })
}
