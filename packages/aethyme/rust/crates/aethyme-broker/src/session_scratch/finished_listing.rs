//! Listing finished runs a bounded page at a time.

use super::*;

/// Finished runs of one scratch directory, in name order from a cursor.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct FinishedRunsListing {
    pub(crate) runs: Vec<FinishedRun>,
    /// Every finished run of the directory is in `runs` (the listing was
    /// not cut at its limit).
    pub(crate) complete: bool,
}

/// [`finished_runs`] in name order, starting with the first run named after
/// `after` and wrapping round, so a caller that stores the last run it
/// judged reaches every run in turn, whatever stays behind (kept or
/// failing) at the front of the order. Read-only.
pub(crate) fn finished_runs_after(
    record: &ScratchRecord,
    after: Option<&str>,
    limit: usize,
) -> FinishedRunsListing {
    let Ok(done) = open_run_container(record, crate::command_temp::DONE_CONTAINER) else {
        return FinishedRunsListing::default();
    };
    let Ok(listing) = std::fs::read_dir(record.path().join(crate::command_temp::DONE_CONTAINER))
    else {
        return FinishedRunsListing::default();
    };
    let mut names = listing
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
        .filter(|name| crate::command_temp::is_run_name(name))
        .collect::<Vec<_>>();
    names.sort_unstable();
    if let Some(after) = after {
        let split = names.partition_point(|name| name.as_str() <= after);
        names.rotate_left(split);
    }
    let mut runs = Vec::new();
    let mut complete = true;
    for name in names {
        if runs.len() >= limit {
            complete = false;
            break;
        }
        if let Some(marker) = read_marker(done.as_raw_fd(), &name) {
            runs.push(FinishedRun { name, marker });
        }
    }
    FinishedRunsListing { runs, complete }
}

/// What one by-path listing of a record's done container says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunsHint {
    /// It lists a finished-run marker name.
    Runs,
    /// It lists none, or there is no done container (`ENOENT`).
    NoRuns,
    /// It could not be read (out of descriptors, denied, not a directory,
    /// an I/O error): nothing is known.
    Unknown,
}

/// Whether `record`'s done container lists a finished-run marker. A hint
/// read by path, never acted on: it only decides whether the verified
/// [`finished_runs`] (a descriptor walk from `/`) is worth its cost for an
/// open session, most of which have no finished run. Only a listing that
/// was read through, or a container that does not exist, says `NoRuns`.
pub(crate) fn finished_runs_hint(record: &ScratchRecord) -> RunsHint {
    let listing = match std::fs::read_dir(record.path().join(crate::command_temp::DONE_CONTAINER)) {
        Ok(listing) => listing,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return RunsHint::NoRuns,
        Err(_) => return RunsHint::Unknown,
    };
    for entry in listing {
        let Ok(entry) = entry else {
            return RunsHint::Unknown;
        };
        if entry
            .file_name()
            .to_str()
            .is_some_and(crate::command_temp::is_run_name)
        {
            return RunsHint::Runs;
        }
    }
    RunsHint::NoRuns
}

/// The scratch entry a finished-run signal named `name` stands for.
pub(super) fn finished_signal_entry(name: &str) -> Option<&str> {
    name.strip_prefix(FINISHED_SIGNAL_PREFIX)
        .filter(|entry| is_entry_name(entry))
}
