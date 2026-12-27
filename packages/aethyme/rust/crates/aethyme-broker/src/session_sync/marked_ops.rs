//! Finding and checking a marked jj operation.

use super::*;

/// The newest rebase operation carrying `marker`, read without snapshotting
/// the working copy so no operation of ours is interleaved. An operation of
/// anyone else, however recent, never matches.
pub(crate) fn find_marked_jj_op(path: &Path, marker: &str) -> Option<String> {
    let listed = crate::vcs::run_jj(
        path,
        &[
            "--ignore-working-copy",
            "op",
            "log",
            "--limit",
            "30",
            "--no-graph",
            "-T",
            "id ++ \"\\t\" ++ user ++ \"\\t\" ++ description.first_line() ++ \"\\n\"",
        ],
    )
    .ok()?;
    listed.lines().find_map(|line| {
        let mut fields = line.splitn(3, '\t');
        let (id, user, description) = (fields.next()?, fields.next()?, fields.next()?);
        (user.contains(marker) && description.starts_with("rebase")).then(|| id.to_string())
    })
}

/// Check that `op` is the marked rebase operation before it is reverted.
pub(crate) fn verify_marked_jj_op(path: &Path, op: &str, marker: &str) -> Result<(), String> {
    let shown = crate::vcs::run_jj(
        path,
        &[
            "--ignore-working-copy",
            "op",
            "show",
            op,
            "--no-op-diff",
            "-T",
            "user ++ \"\\t\" ++ description.first_line()",
        ],
    )?;
    if shown.contains(marker) && shown.contains("\trebase") {
        Ok(())
    } else {
        Err(format!(
            "jj operation {op} is not this catch-up's rebase; it was not reverted"
        ))
    }
}
