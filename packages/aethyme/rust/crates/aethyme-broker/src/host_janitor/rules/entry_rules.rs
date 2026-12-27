//! Rules that take whole entries.

use super::*;

/// Whole directories directly inside each of `parents` whose shallow
/// recency is before the cutoff, sized with a bounded walk.
pub fn whole_entries(
    rule: RuleId,
    root: &Path,
    parents: &[PathBuf],
    cutoff_ms: u64,
    deadline: Instant,
    out: &mut Discovery,
) {
    for parent in parents {
        for (_, path) in child_directories(parent) {
            if Instant::now() >= deadline {
                out.deadline_hit = true;
                out.skip(rule, &path, WalkStop::Deadline.reason());
                return;
            }
            let Some(recency) = shallow_recency(&path) else {
                continue;
            };
            if recency >= cutoff_ms {
                continue;
            }
            match walk(&path, u64::MAX, deadline, WALK_ENTRY_LIMIT, &no_protection) {
                Ok(walked) => out.candidates.push(Candidate {
                    rule,
                    root: root.to_path_buf(),
                    path,
                    bytes: walked.total_bytes,
                    files: walked.total_files,
                    cutoff_ms,
                    removal: Removal::Entry,
                }),
                Err(stop) => {
                    out.deadline_hit |= stop == WalkStop::Deadline;
                    out.skip(rule, &path, stop.reason());
                }
            }
        }
    }
}

/// Registries under a cargo directory (`registry/src/<index>`,
/// `git/checkouts/<repository>`).
pub fn second_level(root: &Path) -> Vec<PathBuf> {
    child_directories(root)
        .into_iter()
        .map(|(_, path)| path)
        .collect()
}
