//! Whether one scratch entry may be removed.

use super::*;

/// Judge one scratchpad at `now_ms`: `Ok(candidate)` when it may go,
/// `Err(reason)` when it is kept. `root` is the agent temp root; it, `s/`
/// (where the scratchpad is renamed aside) and the scratchpad itself must
/// each be trusted directories of `owner_uid`.
#[allow(clippy::too_many_arguments)]
pub fn judge(
    root: &Path,
    scratchpad: &Path,
    owner_uid: u32,
    idle_hours: u64,
    now_ms: u64,
    deadline: Instant,
    cwds: &Cwds,
    live_scratch: &[PathBuf],
) -> Result<Candidate, String> {
    for directory in [root, &root.join("s"), scratchpad] {
        if let Some(reason) = untrusted_directory(directory, owner_uid) {
            return Err(untrusted_reason(reason));
        }
    }
    if let Some(reason) = protected(scratchpad, cwds, live_scratch) {
        return Err(reason.to_string());
    }
    let cutoff = rules::hours_ago(now_ms, idle_hours);
    let walked = rules::walk(
        scratchpad,
        cutoff,
        deadline,
        WALK_ENTRY_LIMIT,
        &aethyme_marker,
    )
    .map_err(|stop| stop.reason().to_string())?;
    if let Some(reason) = walked.protected {
        return Err(reason);
    }
    if walked.newest_ms >= cutoff {
        return Err(format!("changed within {idle_hours} h"));
    }
    Ok(Candidate {
        rule: RuleId::AgentScratch,
        root: root.to_path_buf(),
        path: scratchpad.to_path_buf(),
        bytes: walked.total_bytes,
        files: walked.total_files,
        cutoff_ms: cutoff,
        removal: Removal::Entry,
    })
}
