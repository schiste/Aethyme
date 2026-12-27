//! Git commands and object ids.

use super::*;

pub(crate) fn git_in(root: &Path) -> Command {
    let mut command = crate::git::git_command();
    command.current_dir(root).env("GIT_OPTIONAL_LOCKS", "0");
    command
}

/// Files that differ between two commits; `None` when either is unreadable.
pub(super) fn changed_file_count(root: &Path, from: &str, to: &str) -> Option<usize> {
    let output = crate::phase_telemetry::measured_output(
        git_in(root)
            .args(["diff-tree", "-r", "--name-only", "-z", from, to])
            .stderr(Stdio::null()),
    )
    .ok()?;
    output.status.success().then(|| {
        output
            .stdout
            .split(|byte| *byte == 0)
            .filter(|name| !name.is_empty())
            .count()
    })
}

pub(super) fn hex_oid(oid: &[u8; 20]) -> String {
    use std::fmt::Write as _;
    oid.iter()
        .fold(String::with_capacity(40), |mut text, byte| {
            write!(text, "{byte:02x}").ok();
            text
        })
}

pub(crate) fn parse_oid(text: &str) -> Option<[u8; 20]> {
    if text.len() != 40 {
        return None;
    }
    let mut oid = [0_u8; 20];
    for (position, byte) in oid.iter_mut().enumerate() {
        *byte = u8::from_str_radix(text.get(position * 2..position * 2 + 2)?, 16).ok()?;
    }
    Some(oid)
}
