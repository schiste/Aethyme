//! The default temporary folder of agents.

use super::*;

pub(super) fn uid() -> u32 {
    // SAFETY: geteuid has no preconditions and reads this process's effective user ID.
    unsafe { libc::geteuid() }
}

/// The agent temp root Claude Code uses for this user.
pub fn default_agent_temp(uid: u32) -> PathBuf {
    if cfg!(target_os = "macos") {
        PathBuf::from(format!("/private/tmp/claude-{uid}"))
    } else {
        PathBuf::from(format!("/tmp/claude-{uid}"))
    }
}
