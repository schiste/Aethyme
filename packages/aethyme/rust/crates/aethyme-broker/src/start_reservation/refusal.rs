//! Refusing to remove a reserved checkout.

use super::*;

/// Refuse removing `path` while another start has it reserved; `Err` carries
/// the recorded reason, starting with [`START_IN_PROGRESS`]. A reservation this
/// process holds is its own start's rollback and is allowed.
pub(crate) fn refuse_if_start_in_progress(main_root: &Path, path: &Path) -> Result<(), String> {
    if held_here()
        .lock()
        .is_ok_and(|held| held.contains(&comparable(path)))
    {
        return Ok(());
    }
    if path_is_reserved(main_root, path) {
        return Err(format!(
            "{START_IN_PROGRESS}: a running broker start has reserved {}; it is not removed",
            path.display()
        ));
    }
    Ok(())
}
