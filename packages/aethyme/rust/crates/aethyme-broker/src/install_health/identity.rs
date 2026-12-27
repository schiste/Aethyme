//! Comparing the build identities of the router and engine.

use super::*;

/// The build identity inside a `--version` banner.
///
/// A banner is `<program> <version> (build_revision=<oid>[-dirty] ...)`, and the program name is the
/// one part guaranteed to differ between the two binaries. Everything from the
/// first digit-leading token onward is what must match:
/// `aethyme 0.7.17 (v0.7.17)` and `aethyme-engine-cli 0.7.17 (v0.7.17)` both
/// reduce to `0.7.17 (v0.7.17)`. Newer banners append a build date after that
/// stable identity; it is deliberately omitted so separately installed
/// binaries built from the same source commit do not look split merely because
/// they were built seconds apart.
///
/// Comparing the whole thing, including the exact revision and dirty marker, is deliberate. Two builds
/// from different commits of the same unreleased version share a `version` and
/// differ in the full revision OID, which is precisely the evidence of a split.
pub fn build_identity(banner: &str) -> Option<&str> {
    let banner = banner.trim();
    let offset = banner
        .char_indices()
        .find(|(index, character)| {
            character.is_ascii_digit()
                && (*index == 0 || banner[..*index].ends_with(char::is_whitespace))
        })
        .map(|(index, _)| index)?;
    let identity = banner[offset..].trim();
    Some(
        identity
            .split_once(" build_date=")
            .map_or(identity, |(stable, _)| stable.trim_end()),
    )
}

/// Compare two build identities. Pure, so the interesting cases are testable
/// without installing anything.
pub fn pair_state(router: Option<&str>, engine: Option<&str>) -> PairState {
    match (router, engine) {
        (Some(router), Some(engine)) if router == engine => PairState::Aligned(router.to_string()),
        (Some(router), Some(engine)) => PairState::Split {
            router: router.to_string(),
            engine: engine.to_string(),
        },
        (Some(_), None) => PairState::EngineMissing,
        _ => PairState::Unknown,
    }
}

/// What to say about a pair, or `None` when it is fine.
///
/// `Unknown` is silent on purpose. A machine where a version banner cannot be
/// read has some other problem, and guessing at it here would put a warning in
/// front of every agent on a machine that may be perfectly healthy.
pub fn pair_warning(state: &PairState) -> Option<String> {
    match state {
        PairState::Aligned(_) | PairState::Unknown => None,
        PairState::EngineMissing => Some(format!(
            "`{ENGINE_BINARY}` is not on PATH. It ships with `{ROUTER_BINARY}` and is not \
             optional; install both: cargo install --locked --path \
             packages/aethyme/rust/crates/aethyme-cli && cargo install --locked --path \
             packages/aethyme/rust/crates/aethyme-engine"
        )),
        PairState::Split { router, engine } => Some(format!(
            "router and engine are from different builds ({ROUTER_BINARY} {router}, \
             {ENGINE_BINARY} {engine}). They are one product in two binaries and a split \
             pair can fail in ways neither version explains. Reinstall both from the same \
             tree, in one go: cargo install --locked --path \
             packages/aethyme/rust/crates/aethyme-cli && cargo install --locked --path \
             packages/aethyme/rust/crates/aethyme-engine"
        )),
    }
}
