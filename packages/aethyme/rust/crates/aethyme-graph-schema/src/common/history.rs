//! The bounded per-node modification history.

use serde::{Deserialize, Serialize};

mod read;

/// A single modification event on a node, as recorded from git.
///
/// `commit` is a git SHA (any length — hex string). `unix_timestamp`
/// is seconds since 1970-01-01 UTC; integer to preserve determinism
/// (no `chrono::DateTime` library version drift, no float).
/// `author` is the commit author name or email (whichever git
/// reports).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
pub struct Modification {
    pub commit: Box<str>,
    pub unix_timestamp: u64,
    pub author: Box<str>,
}

/// Bounded ring buffer of the last three [`Modification`] entries.
///
/// Per schema doc §7: every node carries a `modification_history` of
/// at most 3 entries, ordered most-recent-first, with evict-oldest
/// semantics. The size cap (3) is a deliberate compromise between
/// "no history" (loses too much) and "full revision history"
/// (storage and complexity explosion). Three covers most "who
/// recently touched this?" queries; deeper history requires
/// consulting git directly.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(transparent)]
pub struct ModificationHistory {
    /// Most recent first. Length 0..=3.
    entries: Vec<Modification>,
}

impl ModificationHistory {
    /// The hard cap on stored entries.
    pub const MAX_ENTRIES: usize = 3;

    /// Construct an empty history.
    pub const fn new() -> Self {
        ModificationHistory {
            entries: Vec::new(),
        }
    }

    /// Construct from a list, taking the first [`Self::MAX_ENTRIES`]
    /// in the given order (which is assumed to be most-recent-first).
    /// Longer inputs are truncated; shorter inputs are accepted as-is.
    pub fn from_most_recent_first(entries: Vec<Modification>) -> Self {
        let mut entries = entries;
        entries.truncate(Self::MAX_ENTRIES);
        ModificationHistory { entries }
    }

    /// Record a new most-recent modification. If the buffer is at
    /// capacity, evicts the oldest entry.
    pub fn push_most_recent(&mut self, m: Modification) {
        self.entries.insert(0, m);
        if self.entries.len() > Self::MAX_ENTRIES {
            self.entries.truncate(Self::MAX_ENTRIES);
        }
    }
}

impl<'de> Deserialize<'de> for ModificationHistory {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let entries = <Vec<Modification> as Deserialize>::deserialize(d)?;
        if entries.len() > Self::MAX_ENTRIES {
            return Err(serde::de::Error::custom(format!(
                "ModificationHistory: deserialized {} entries, but \
                 the buffer caps at {}",
                entries.len(),
                Self::MAX_ENTRIES,
            )));
        }
        Ok(ModificationHistory { entries })
    }
}
