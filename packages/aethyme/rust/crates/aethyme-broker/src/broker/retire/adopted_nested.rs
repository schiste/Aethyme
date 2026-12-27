//! Repositories an adopted checkout holds that its own Git never mentions.
//!
//! A clone in an ignored folder is not a worktree of this repository, so the
//! worktree inventory does not list it, and the snapshot reads no ignored
//! file. Its commits exist nowhere the broker looks: retiring the checkout
//! would delete the only copy.

use super::*;
use std::time::Duration;

/// The most one checkout may cost a lap. A checkout that needs more is kept,
/// and remembered, instead of taking every later lap's time.
const SCAN_BUDGET: Duration = Duration::from_secs(20);
const LISTING_MAX: usize = 16 * 1024 * 1024;

/// Whether an ignored folder of `worktree` holds a repository, or may: a
/// scan that cannot finish answers yes. A folder that proves itself
/// regenerable (a package manager's or Cargo's own) is not entered.
pub(super) fn may_hold_repository(worktree: &Path, deadline: Instant) -> bool {
    let _span = crate::phase_telemetry::span("checkout_retirement_nested_scan");
    let deadline = deadline.min(Instant::now() + SCAN_BUDGET);
    let Some(mut folders) = ignored_folders(worktree, deadline) else {
        return true;
    };
    while let Some(folder) = folders.pop() {
        if regenerable(&folder) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&folder) else {
            return true;
        };
        let mut bare = 0;
        for entry in entries {
            if Instant::now() >= deadline {
                return true;
            }
            let Ok((name, kind)) = entry.and_then(|e| Ok((e.file_name(), e.file_type()?))) else {
                return true;
            };
            if name == ".git" {
                return true;
            }
            // A bare repository has no `.git`, only these three at its top.
            bare += usize::from(
                (name == "HEAD" && kind.is_file())
                    || ((name == "objects" || name == "refs") && kind.is_dir()),
            );
            if kind.is_dir() {
                folders.push(folder.join(name));
            }
        }
        if bare == 3 {
            return true;
        }
    }
    false
}

/// The topmost ignored folders; `None` when Git could not list them.
fn ignored_folders(worktree: &Path, deadline: Instant) -> Option<Vec<PathBuf>> {
    let mut command = crate::git::readonly_listing_command(
        worktree,
        &[
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
            "-z",
        ],
    );
    let budget = deadline.saturating_duration_since(Instant::now());
    let Ok(crate::bounded_output::LimitedOutput::Completed(output)) =
        crate::bounded_output::output_limited(&mut command, budget, LISTING_MAX)
    else {
        return None;
    };
    output.status.success().then(|| {
        output
            .stdout
            .split(|byte| *byte == 0)
            .filter_map(|record| record.strip_suffix(b"/"))
            .map(|record| worktree.join(super::super::snapshot::path_from_bytes(record)))
            .collect()
    })
}

fn regenerable(folder: &Path) -> bool {
    folder
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(super::super::strip::StripKind::for_name)
        .is_some_and(|kind| kind.witness(folder, &[]).is_ok())
}
