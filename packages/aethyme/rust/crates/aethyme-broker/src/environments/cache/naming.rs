//! Names, deadlines and errors shared by cache operations.

use super::CACHE_GC_MAX_DURATION;
use crate::environments::exec::DriverError;
use std::time::Instant;

pub(super) fn cache_gc_deadline(deadline: Option<Instant>) -> Option<Instant> {
    let ceiling = Instant::now() + CACHE_GC_MAX_DURATION;
    Some(deadline.map_or(ceiling, |deadline| deadline.min(ceiling)))
}

pub(super) fn io(what: &str) -> impl FnOnce(std::io::Error) -> DriverError + '_ {
    move |source| DriverError::Io {
        what: what.to_string(),
        source,
    }
}

pub(super) fn short(digest: &str) -> &str {
    &digest[..16.min(digest.len())]
}

pub(in crate::environments) fn repository_dir(repository: &str) -> String {
    repository
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(48)
        .collect()
}
