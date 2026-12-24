//! Source identity of the running binary, handed over at process start.
//!
//! The binaries embed the Git revision and commit through their build scripts
//! and call [`install`] before anything else runs. The libraries read it back
//! from here and must not embed it: a library that did would be recompiled,
//! with everything that depends on it, at every commit.

use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(test)]
mod tests;

static IDENTITY: OnceLock<BuildIdentity> = OnceLock::new();

/// Either field is empty when the build had no usable Git checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildIdentity {
    /// Exact commit OID, plus `-dirty` when tracked files differed.
    pub revision: String,
    pub commit: String,
}

/// Register the identity the running binary embeds. Call it first in `main`.
///
/// # Panics
///
/// When a different identity was installed or already read, because a socket
/// name or handshake may have been derived from it.
pub fn install(revision: &str, commit: &str) {
    let identity = BuildIdentity {
        revision: revision.to_owned(),
        commit: commit.to_owned(),
    };
    assert_eq!(
        IDENTITY.get_or_init(|| identity.clone()),
        &identity,
        "the build identity must be installed once, before its first use"
    );
}

/// The installed identity, or one unique to this process when none was
/// installed, so an unidentified build never matches any other process.
pub fn current() -> &'static BuildIdentity {
    IDENTITY.get_or_init(unregistered)
}

fn unregistered() -> BuildIdentity {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let label = format!("unregistered-{}-{nanos}", std::process::id());
    BuildIdentity {
        revision: label.clone(),
        commit: label,
    }
}

/// `<version> (build_revision=<revision> build_commit=<commit>)`: the identity
/// part of the `--version` banner, which readiness checks compare exactly.
impl std::fmt::Display for BuildIdentity {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{} (", env!("CARGO_PKG_VERSION"))?;
        if !self.revision.is_empty() {
            write!(formatter, "build_revision={} ", self.revision)?;
        }
        let commit = match self.commit.as_str() {
            "" => "unknown",
            commit => commit,
        };
        write!(formatter, "build_commit={commit})")
    }
}
