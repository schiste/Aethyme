//! Finding toolchains that are no longer needed.

use super::*;

/// Propose the toolchains nothing needs. `evidence` is read only when there
/// is something old enough to judge.
pub fn discover(
    home: &Path,
    cutoff_ms: u64,
    deadline: Instant,
    evidence: &mut dyn FnMut() -> Evidence,
    out: &mut Discovery,
) {
    let _span = crate::phase_telemetry::span("host_janitor_toolchains");
    let mut old: Vec<(RuleId, PathBuf, PathBuf)> = Vec::new();
    for (rule, root) in [
        (RuleId::RustToolchain, home.join(".rustup/toolchains")),
        (RuleId::NodeImage, home.join(".volta/tools/image/node")),
    ] {
        // `child_directories` leaves out links: `rustup toolchain link`
        // builds are the owner's, not downloads.
        for (_, path) in rules::child_directories(&root) {
            match kept_by_itself(rule, &path, cutoff_ms) {
                Some(reason) => out.skip(rule, &path, reason),
                None => old.push((rule, root.clone(), path)),
            }
        }
    }
    if old.is_empty() {
        return;
    }
    let evidence = evidence();
    for (rule, root, path) in old {
        if let Some(reason) = needed(rule, &path, cutoff_ms, &evidence) {
            out.skip(rule, &path, reason);
            continue;
        }
        match rules::walk(&path, u64::MAX, deadline, rules::WALK_ENTRY_LIMIT, &|_| {
            None
        }) {
            Ok(walked) => out.candidates.push(Candidate {
                rule,
                root,
                path,
                bytes: walked.total_bytes,
                files: walked.total_files,
                cutoff_ms,
                removal: Removal::Entry,
            }),
            Err(stop) => {
                out.deadline_hit |= stop == rules::WalkStop::Deadline;
                out.skip(rule, &path, stop.reason());
            }
        }
    }
}
