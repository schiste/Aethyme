//! Whether an aged build directory may be removed.

use super::*;

/// What is known about one Cargo target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuildDirFacts {
    /// It carries Cargo's `CACHEDIR.TAG`.
    pub tagged: bool,
    /// Proven to hold no tracked file and to be ignored (or outside every
    /// checkout); `None` when that could not be proven either way.
    pub untracked: Option<bool>,
    /// A build holds one of its profiles' `.cargo-lock`.
    pub build_running: bool,
    /// When it was last used (epoch ms); 0 when unknown.
    pub last_use_ms: u64,
}

/// What becomes of one Cargo target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildDirVerdict {
    /// Unused for the max age: removed whole.
    Remove,
    /// Used within the max age: kept, its superseded generations pruned.
    Active,
    /// A build holds it now.
    BuildRunning,
    /// Nothing proves it removable; the reason.
    Unproven(&'static str),
}

/// The verdict on a Cargo target at `now_ms` under `max_age`.
pub fn judge_build_dir(facts: BuildDirFacts, now_ms: u64, max_age: Duration) -> BuildDirVerdict {
    if !facts.tagged {
        return BuildDirVerdict::Unproven("no_cachedir_tag");
    }
    if facts.untracked != Some(true) {
        return BuildDirVerdict::Unproven("tracked_or_not_ignored");
    }
    if facts.build_running {
        return BuildDirVerdict::BuildRunning;
    }
    if facts.last_use_ms == 0 {
        return BuildDirVerdict::Unproven("last_use_unknown");
    }
    if now_ms.saturating_sub(facts.last_use_ms) < duration_ms(max_age) {
        BuildDirVerdict::Active
    } else {
        BuildDirVerdict::Remove
    }
}
