//! Guards telling the move into the trash what the caller already proved.

use super::*;

/// Tells the move into the trash that the caller proved `session_id`'s
/// checkout identity itself (parking, under its lifecycle claim), until
/// dropped. It answers only the reuse guard's "creation time unknown"; every
/// other reuse refusal still applies.
pub(in super::super) struct CheckoutIdentityProvenScope(pub(super) Option<i64>);

impl CheckoutIdentityProvenScope {
    pub(in super::super) fn enter(session_id: i64) -> Self {
        Self(IDENTITY_PROVEN_BY_CALLER.with(|cell| cell.replace(Some(session_id))))
    }
}

impl Drop for CheckoutIdentityProvenScope {
    fn drop(&mut self) {
        IDENTITY_PROVEN_BY_CALLER.with(|cell| cell.set(self.0));
    }
}

/// Tells the move into the trash that a snapshot holds `session_id`'s
/// checkout until dropped (see [`SNAPSHOT_COVERS`]). `holder_overridden` is
/// set when the recorded holder's liveness was overridden by the deadline.
pub(in super::super) struct SnapshotCoversScope(Option<(i64, bool)>);

impl SnapshotCoversScope {
    pub(in super::super) fn enter(session_id: i64, holder_overridden: bool) -> Self {
        Self(SNAPSHOT_COVERS.with(|cell| cell.replace(Some((session_id, holder_overridden)))))
    }
}

impl Drop for SnapshotCoversScope {
    fn drop(&mut self) {
        SNAPSHOT_COVERS.with(|cell| cell.set(self.0));
    }
}
