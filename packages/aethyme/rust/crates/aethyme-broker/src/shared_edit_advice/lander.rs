//! Who should land first, and how to rebase.

use super::*;

/// Which session should land the shared change, and why, stated so an
/// operator can check the choice rather than trust it.
///
/// The session that already holds the shared change commits it with the
/// least rework, so the earlier first commit wins; a declared rewrite or
/// removal outranks an extension, because the extension would otherwise be
/// built on a shape that is going away. Ties go to the lower session id, so
/// the same pair always yields the same answer.
pub(crate) fn choose_lander(a: (i64, &SideEvidence), b: (i64, &SideEvidence)) -> (i64, String) {
    let ((low, low_side), (high, high_side)) = if a.0 <= b.0 { (a, b) } else { (b, a) };
    match (low_side.first_touch, high_side.first_touch) {
        (Some(x), Some(y)) if x != y => {
            let (lander, other) = if x < y { (low, high) } else { (high, low) };
            return (
                lander,
                format!(
                    "session {lander} committed the shared change first, so it can land it with \
                     the least rework; session {other} then rebases onto it"
                ),
            );
        }
        (Some(_), None) => {
            return (
                low,
                format!("only session {low} has committed the shared change so far"),
            );
        }
        (None, Some(_)) => {
            return (
                high,
                format!("only session {high} has committed the shared change so far"),
            );
        }
        _ => {}
    }
    if low_side.rewrites != high_side.rewrites {
        let lander = if low_side.rewrites { low } else { high };
        return (
            lander,
            format!(
                "session {lander} rewrites or removes the shared target; landing that first \
                 lets the other session build on the shape that will exist"
            ),
        );
    }
    (
        low,
        format!("neither side is further along, so the lower session id ({low}) lands it"),
    )
}

fn quote(path: &str) -> String {
    format!("'{}'", path.replace('\'', r"'\''"))
}

pub(super) fn rebase_command(worktree: &str, remote: &str, branch: &str) -> String {
    let worktree = quote(worktree);
    format!("git -C {worktree} fetch {remote} && git -C {worktree} rebase {remote}/{branch}")
}
