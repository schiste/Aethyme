//! Short flags and forced refspecs.

use super::*;

/// True when a bundled short-option argument such as `-fdx` or `-uf`
/// includes `flag`. Matching `has_any` against `-f` alone misses bundles.
pub(super) fn has_short_flag(args: &[String], flag: char) -> bool {
    args.iter().any(|arg| {
        arg.strip_prefix('-').is_some_and(|flags| {
            !flags.is_empty()
                && !flags.starts_with('-')
                && flags.chars().all(|ch| ch.is_ascii_alphabetic())
                && flags.contains(flag)
        })
    })
}

/// Positional refspecs led by `+` force-update their destination.
pub(super) fn has_forced_refspec(args: &[String]) -> bool {
    args.iter()
        .skip(1)
        .any(|arg| arg.starts_with('+') && arg.len() > 1)
}
