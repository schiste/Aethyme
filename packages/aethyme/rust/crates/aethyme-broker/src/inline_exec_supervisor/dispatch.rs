//! The helper's entry point.

use super::*;

/// Reserved protocol dispatch runs before ordinary CLI routing and before any
/// broker open. The exact version and argument shape are required.
pub(crate) fn dispatch(args: &[String]) -> Option<u8> {
    let first = args.first()?;
    if !first.starts_with("--aethyme-inline-exec-supervisor") {
        return None;
    }
    if args.len() != 1 || first != FLAG {
        return Some(125);
    }
    #[cfg(unix)]
    {
        Some(run_helper().unwrap_or(125))
    }
    #[cfg(not(unix))]
    Some(125)
}

#[cfg(not(unix))]
pub(crate) fn dispatch(args: &[String]) -> Option<u8> {
    let first = args.first()?;
    first
        .starts_with("--aethyme-inline-exec-supervisor")
        .then_some(125)
}
