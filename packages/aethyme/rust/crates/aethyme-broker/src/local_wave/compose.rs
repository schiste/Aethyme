//! The public entry to composing a wave.

use super::*;

/// One durable dispatch. Replaying a completed composition returns its stored
/// candidate; a crash during dispatch is explicit, never silently retried.
pub fn compose(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    repo: &Path,
    wave_id: &RecordId,
) -> Result<Wave, WaveError> {
    Ok(compose_with_source(store, owner, repo, wave_id)?.wave)
}
