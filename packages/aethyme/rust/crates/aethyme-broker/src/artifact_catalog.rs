//! The one list of directory names the broker treats as regenerable build
//! output.
//!
//! Three paths delete build output: the unattended sweep and `gc plan`
//! (`gc.rs`), the reviewed `gc reclaim` (`reclaim.rs`), and primary-checkout
//! storage cleanup (`storage.rs`). They used to keep separate lists that
//! disagreed: the sweep knew only `target` and `node_modules`, so a closed
//! session's `.venv` survived every sweep even though `gc reclaim` would have
//! removed it, and no path knew `.pnpm-store`.
//!
//! Every entry here is a name *and* a witness. A reviewed path may act on the
//! name alone, because an operator reads the plan and Git must still report
//! the directory ignored and untracked. The unattended sweep has no reader, so
//! it acts only on entries marked [`ArtifactKind::unattended`], and only once
//! the witness is present.

use crate::retention::is_safe_artefact_directory_name;
use std::path::Path;

mod lookup;
mod witness;

pub(crate) use lookup::is_catalogued;
pub(crate) use lookup::is_reviewed_only;
pub(crate) use lookup::unattended_witness;

/// Evidence that a directory with a catalogued name really is the build
/// output that name suggests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArtifactWitness {
    /// A file the producing tool always writes at the top of the directory.
    File(&'static str),
    /// The directory holds at least one entry. Used where no marker file
    /// exists; an empty directory holds nothing worth reclaiming.
    NonEmptyDirectory,
}

/// One catalogued build-output directory name.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ArtifactKind {
    pub name: &'static str,
    pub witness: ArtifactWitness,
    /// Whether the unattended sweep may remove it without an operator reading
    /// a plan first. False for names generic enough that a project may use
    /// them for something it cannot rebuild.
    pub unattended: bool,
}

/// The built-in catalog. Deliberately narrow: "large and ignored" would also
/// match a downloaded dataset or a local database nobody can rebuild, and
/// every path that reads this list deletes things.
pub(crate) const CATALOG: &[ArtifactKind] = &[
    // Cargo writes `CACHEDIR.TAG` into every target directory it creates.
    ArtifactKind {
        name: "target",
        witness: ArtifactWitness::File("CACHEDIR.TAG"),
        unattended: true,
    },
    // npm, pnpm and yarn all reinstall it from the lockfile.
    ArtifactKind {
        name: "node_modules",
        witness: ArtifactWitness::NonEmptyDirectory,
        unattended: true,
    },
    // `venv` and `uv venv` both write `pyvenv.cfg`; without it the directory
    // is not a virtual environment and is left alone.
    ArtifactKind {
        name: ".venv",
        witness: ArtifactWitness::File("pyvenv.cfg"),
        unattended: true,
    },
    // pnpm's content-addressable store, placed inside the checkout when the
    // store directory resolves there. Every file in it is re-downloaded by
    // the next install.
    ArtifactKind {
        name: ".pnpm-store",
        witness: ArtifactWitness::NonEmptyDirectory,
        unattended: true,
    },
    // Common output names with no marker a tool reliably writes, and a name a
    // project may use for hand-maintained content. Reviewed paths only.
    ArtifactKind {
        name: "build",
        witness: ArtifactWitness::NonEmptyDirectory,
        unattended: false,
    },
    ArtifactKind {
        name: "dist",
        witness: ArtifactWitness::NonEmptyDirectory,
        unattended: false,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_catalog_name_is_a_safe_single_component() {
        for kind in CATALOG {
            assert!(is_safe_artefact_directory_name(kind.name), "{}", kind.name);
            assert!(!kind.name.contains('/'), "{}", kind.name);
        }
    }

    /// The two lanes read one table, so they cannot drift apart again: every
    /// name the sweep may remove is also one a reviewed plan proposes.
    #[test]
    fn every_unattended_name_is_also_reviewable() {
        for kind in CATALOG {
            assert!(is_catalogued(kind.name, &[]), "{}", kind.name);
            assert_eq!(
                unattended_witness(kind.name, &[]).is_some(),
                kind.unattended,
                "{}",
                kind.name
            );
        }
    }

    #[test]
    fn generic_names_are_reviewed_only_unless_configured() {
        for name in ["build", "dist"] {
            assert!(unattended_witness(name, &[]).is_none(), "{name}");
            assert!(is_reviewed_only(name, &[]), "{name}");
            assert!(
                unattended_witness(name, &[name.to_string()]).is_some(),
                "an explicit configuration opts {name} in"
            );
        }
    }

    #[test]
    fn configuration_cannot_weaken_a_built_in_witness() {
        assert_eq!(
            unattended_witness(".venv", &[".venv".into()]),
            Some(ArtifactWitness::File("pyvenv.cfg"))
        );
    }
}
