//! Whether a Claude session is still running in a project.

use super::*;

/// Claude Code's project directory name for a working directory: every
/// UTF-16 code unit other than an ASCII letter or digit becomes `-`, as
/// Node's string replace does (a character outside the Basic Multilingual
/// Plane is two code units, so two dashes).
pub(crate) fn project_dir_name(cwd: &Path) -> String {
    cwd.to_string_lossy()
        .encode_utf16()
        .map(|unit| match u8::try_from(unit) {
            Ok(byte) if byte.is_ascii_alphanumeric() => char::from(byte),
            _ => '-',
        })
        .collect()
}

fn related(a: &str, b: &str) -> bool {
    if a == b
        || a.strip_prefix(b).is_some_and(|rest| rest.starts_with('-'))
        || b.strip_prefix(a).is_some_and(|rest| rest.starts_with('-'))
    {
        return true;
    }
    // A possibly truncated name (cut anywhere, perhaps with a suffix added
    // after the cut): related when the names agree up to the shorter one or
    // for at least the truncation length.
    if a.len().max(b.len()) < PLAUSIBLE_TRUNCATION {
        return false;
    }
    let common = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
    let shorter = a.len().min(b.len());
    common > 0 && common >= shorter.min(PLAUSIBLE_TRUNCATION)
}

/// Whether any of `processes` may be the live session of a transcript in
/// project directory `project` with session id `session_id`. Errs towards
/// "live": an unreadable working directory matches, and so does a project
/// directory nested in or enclosing the process's.
pub(crate) fn claude_session_live(
    processes: &[ClaudeProcess],
    project: &str,
    session_id: Option<&str>,
) -> bool {
    processes.iter().any(|process| {
        let named = session_id.is_some_and(|id| {
            providers::uuids_in(&process.args)
                .iter()
                .any(|found| found == id)
        });
        named
            || match &process.cwd {
                None => true,
                Some(cwd) => related(&project_dir_name(cwd), project),
            }
    })
}
