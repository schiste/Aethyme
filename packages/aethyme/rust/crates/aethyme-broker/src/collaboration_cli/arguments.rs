//! Reading flag values and the operation id.

use super::*;

/// The largest decision file `brief attach` reads; a valid brief is far
/// smaller (2048 prose bytes, 150 tokens).
pub(super) const MAX_BRIEF_FILE_BYTES: u64 = 64 * 1024;

/// The largest analysis envelope `context --analysis` reads.
pub(super) const MAX_ANALYSIS_FILE_BYTES: u64 = 1024 * 1024;

pub(super) fn flag_value<'a>(rest: &[&'a str], name: &str) -> Result<Option<&'a str>, Failure> {
    match rest.iter().position(|word| *word == name) {
        None => Ok(None),
        Some(index) => rest
            .get(index + 1)
            .copied()
            .filter(|value| !value.starts_with("--"))
            .map(Some)
            .ok_or_else(|| Failure::usage(format!("{name} needs a value"))),
    }
}

pub(super) fn no_extra(
    rest: &[&str],
    allowed_flags: &[&str],
    positional: usize,
) -> Result<(), Failure> {
    let mut seen_positional = 0;
    let mut iter = rest.iter();
    while let Some(word) = iter.next() {
        if allowed_flags.contains(word) {
            iter.next();
        } else if word.starts_with("--") {
            return Err(Failure::usage(format!("unknown flag {word}")));
        } else {
            seen_positional += 1;
        }
    }
    if seen_positional != positional {
        return Err(Failure::usage("unexpected arguments"));
    }
    Ok(())
}

pub(super) fn operation(rest: &[&str]) -> Result<OperationId, Failure> {
    no_extra(rest, &["--operation"], 0)?;
    let id = flag_value(rest, "--operation")?
        .ok_or_else(|| Failure::usage("--operation <id> is required"))?;
    OperationId::parse(id).map_err(|error| Failure::domain(error.code(), error.to_string()))
}
