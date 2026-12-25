//! Finding scratch candidates.

use super::*;

/// Idle scratchpads under `<agent temp>/s`.
#[allow(clippy::too_many_arguments)]
pub fn discover(
    agent_temp: &Path,
    owner_uid: u32,
    idle_hours: u64,
    now_ms: u64,
    deadline: Instant,
    cwds: &Cwds,
    live_scratch: &[PathBuf],
    out: &mut Discovery,
) {
    let _span = crate::phase_telemetry::span("host_janitor_scratch_discover");
    let root = agent_temp.join("s");
    // The agent temp root and `s/` must be trusted: never a link, never
    // another user's, never writable by anyone else. Missing means nothing
    // to do; anything else is recorded and the rule skipped.
    for directory in [agent_temp, &root] {
        match untrusted_directory(directory, owner_uid) {
            None => {}
            Some("missing") => return,
            Some(reason) => {
                out.skip(RuleId::AgentScratch, directory, untrusted_reason(reason));
                return;
            }
        }
    }
    for (name, path) in rules::child_directories(&root) {
        if aethyme_owned_name(&name) {
            out.skip(
                RuleId::AgentScratch,
                &path,
                format!("aethyme_owned ({name})"),
            );
            continue;
        }
        match judge(
            agent_temp,
            &path,
            owner_uid,
            idle_hours,
            now_ms,
            deadline,
            cwds,
            live_scratch,
        ) {
            Ok(candidate) => out.candidates.push(candidate),
            Err(reason) => {
                if reason.starts_with("aethyme") {
                    crate::phase_telemetry::add("host_janitor_kept_aethyme_owned", Duration::ZERO);
                } else if reason == "process_cwd_inside" {
                    crate::phase_telemetry::add("host_janitor_kept_live_cwd", Duration::ZERO);
                } else if reason == rules::WalkStop::Deadline.reason() {
                    out.deadline_hit = true;
                }
                out.skip(RuleId::AgentScratch, &path, reason);
            }
        }
    }
}
