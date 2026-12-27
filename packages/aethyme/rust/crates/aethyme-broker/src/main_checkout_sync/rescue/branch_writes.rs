//! Creating and withdrawing the rescue branch.

use super::*;

pub(super) fn create_branch(ctx: &Ctx<'_>, reference: &str, commit: &str) -> Outcome<()> {
    let transaction = format!("create {reference} {commit}\n");
    ctx.bytes(
        &["update-ref", "--stdin"],
        None,
        Some(transaction.as_bytes()),
        false,
    )?;
    Ok(())
}

/// Take back what a refused rescue created: the branch and the bundle. The
/// checkout was never changed, so nothing else needs undoing.
pub(super) fn withdraw(ctx: &Ctx<'_>, reference: &str, commit: &str, bundle: Option<&Path>) {
    ctx.call(
        &["update-ref", "-d", reference, commit],
        None,
        None,
        false,
        &[],
    )
    .ok();
    if let Some(bundle) = bundle {
        std::fs::remove_file(bundle).ok();
    }
}
