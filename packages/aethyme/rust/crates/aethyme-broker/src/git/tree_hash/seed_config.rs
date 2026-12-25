//! Why a seed is refused, and the settings it needs.

use super::*;

/// Set `AETHYME_TREE_HASH_SEED=off` to always take the full tree hash.
pub(super) const TREE_HASH_SEED_ENV: &str = "AETHYME_TREE_HASH_SEED";

/// Settings every seeded tree-hash Git command runs with, whatever the
/// repository or user configures: stat matching as strict as Git's default,
/// and no source of "unchanged" other than the stat data itself.
pub(super) const SEEDED_GIT_CONFIG: [&str; 10] = [
    "-c",
    "core.ignoreStat=false",
    "-c",
    "core.trustctime=true",
    "-c",
    "core.checkStat=default",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "core.untrackedCache=false",
];

/// Why the seeded tree hash gave way to the full one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SeedFallback {
    SwitchedOff,
    /// The checkout's index or Git directory could not be read or copied.
    Unreadable,
    /// The index changed while it was copied.
    IndexMoving,
    /// The copy's modification time could not be made the original's: a
    /// later one would stop Git re-reading entries edited in the second the
    /// original was written.
    TimestampNotKept,
    /// An entry is assume-unchanged or skip-worktree.
    EntryFlags,
    /// The index still names another tree than HEAD after staged entries
    /// were put back (unmerged entries, or too many differences).
    IndexNotHead,
    /// An attribute or setting converts content between files and Git.
    ContentConversion,
    /// A Git command failed or printed something unexpected.
    GitFailed,
    /// The checkout's file system is not known to keep a real inode change
    /// time and inode number (exFAT, FAT, SMB, NFS and the like synthesize
    /// or do not maintain them), so stat data cannot vouch for content.
    FsUntrusted,
}

impl SeedFallback {
    pub(crate) fn counter(self) -> &'static str {
        match self {
            Self::SwitchedOff => "tree_hash_seed_fallback_switched_off",
            Self::Unreadable => "tree_hash_seed_fallback_unreadable",
            Self::IndexMoving => "tree_hash_seed_fallback_index_moving",
            Self::TimestampNotKept => "tree_hash_seed_fallback_timestamp_not_kept",
            Self::EntryFlags => "tree_hash_seed_fallback_entry_flags",
            Self::IndexNotHead => "tree_hash_seed_fallback_index_not_head",
            Self::ContentConversion => "tree_hash_seed_fallback_content_conversion",
            Self::GitFailed => "tree_hash_seed_fallback_git_failed",
            Self::FsUntrusted => "tree_hash_seed_fs_untrusted",
        }
    }
}

/// A Git command run against the seeded index.
pub(super) type SeededGit<'a> = dyn Fn(&[&str], &mut bool) -> Result<Vec<u8>, SeedFallback> + 'a;
