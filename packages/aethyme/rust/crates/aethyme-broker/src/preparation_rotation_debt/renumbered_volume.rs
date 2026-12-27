//! A volume whose device number changed.

use super::*;

/// Filesystem keys (device number and filesystem ID) that one recovery pass
/// proved name the same volume as the cache root shows now. macOS gives an
/// external volume a new device number (and so a new filesystem ID) when it
/// returns in another disk slot; every debt payload, in-cache witness, stage
/// intent, stage proof and tree witness saved before that names an old key,
/// and the exact comparison refused all of them forever.
///
/// The proof is made once per recovery call (`prove_renumbered_debt_volume`)
/// and held only for that call through [`RenumberedVolumeScope`]. Every key
/// in it is bound to the live volume UUID: the key the debt saved, proven by
/// a recorded UUID or the root marker, and any key recorded for this cache
/// root under that same UUID by an earlier re-proven recovery (so a second
/// renumber before the debt completes is proven too). It equates these keys
/// with each other and with the live key, and nothing else: inode numbers
/// still have to match and any other key still differs. Linux and every other
/// target never establish one, because they have no stable volume
/// identifier; their comparison stays exact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RenumberedVolume {
    pub(super) saved_keys: Vec<(u64, String)>,
    pub(super) live_key: (u64, String),
}

impl RenumberedVolume {
    pub(super) fn new(saved: &DirectoryIdentity, live: &DirectoryIdentity) -> Self {
        Self {
            saved_keys: vec![(saved.device, saved.filesystem_id.clone())],
            live_key: (live.device, live.filesystem_id.clone()),
        }
    }

    /// Add a key recorded under the live volume UUID.
    pub(super) fn with_key(mut self, key: (u64, String)) -> Self {
        if key != self.live_key && !self.saved_keys.contains(&key) {
            self.saved_keys.push(key);
        }
        self
    }

    fn proves(&self, key: (u64, &str)) -> bool {
        (self.live_key.0, self.live_key.1.as_str()) == key
            || self
                .saved_keys
                .iter()
                .any(|(device, filesystem_id)| (*device, filesystem_id.as_str()) == key)
    }

    pub(super) fn equates(&self, left: &DirectoryIdentity, right: &DirectoryIdentity) -> bool {
        self.proves(left.filesystem_key()) && self.proves(right.filesystem_key())
    }
}

/// What one recovery call established about renumbered records: the proven
/// volume, or the condition a proof that was attempted but not required
/// failed on, so a record that does need it is refused with that condition.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct VolumeProof {
    pub(super) renumbered: Option<RenumberedVolume>,
    pub(super) unproven: Option<&'static str>,
}
