//! Whether this process registered an identity, and its stand-in when not.

use super::{BuildIdentity, IDENTITY};
use std::time::{SystemTime, UNIX_EPOCH};

const UNREGISTERED: &str = "unregistered-";

/// Whether `main` of an Aethyme program called [`super::install`]. A test program
/// never does, and must not start itself as `aethyme <command>`: its harness
/// takes the words for test name filters and runs every match.
pub fn is_installed() -> bool {
    IDENTITY
        .get()
        .is_some_and(|identity| !identity.revision.starts_with(UNREGISTERED))
}

pub(super) fn unregistered() -> BuildIdentity {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let label = format!("{UNREGISTERED}{}-{nanos}", std::process::id());
    BuildIdentity {
        revision: label.clone(),
        commit: label,
    }
}
