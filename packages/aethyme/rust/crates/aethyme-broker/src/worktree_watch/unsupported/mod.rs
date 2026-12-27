//! Stand-ins where file watching is unsupported: every command asks Git.

use super::Miss;
use std::path::Path;

mod supervisor;

pub(super) use supervisor::request_supervisor;

pub(super) struct Observed;

pub(super) fn observe(_: &Path, _: &Path, _: &str) -> Result<Observed, Miss> {
    Err(Miss::Unsupported)
}

pub(super) fn read_answer(_: &Path, _: &Observed) -> Result<Vec<String>, Miss> {
    Err(Miss::Unsupported)
}

pub(super) fn claim(_: &Path, _: &Observed) -> bool {
    false
}

pub(super) fn write_answer(_: &Path, _: &Observed, _: &[String]) {}
