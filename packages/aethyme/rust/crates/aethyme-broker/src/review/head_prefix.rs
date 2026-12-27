//! Resolving an abbreviated head commit.

use super::*;

pub(super) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

/// Resolve an abbreviated head against the heads already recorded for one
/// dimension, the way `git` resolves a short commit everywhere else.
///
/// `review ledger` prints twelve characters and `review state` matched on
/// forty, so the value an operator could see was the one value the command
/// refused -- while its refusal pointed them back at the ledger. That is a
/// closed loop, and it is the shape this repository keeps shipping: a negative
/// result ("no such review") that cannot be told apart from a usage error
/// ("you abbreviated it").
///
/// Widening the accepted spelling has to come with a floor, or it swallows the
/// malformed case along with the intended one -- which is the same defect
/// mirrored, and is what the first version of this did. So a prefix is checked
/// for being a commit abbreviation *before* it is matched against anything:
/// `Ok(None)` must mean "no recorded head begins with this", never "you passed
/// nothing and every head begins with nothing".
///
/// Matching is case-insensitive because `git rev-parse E53B60A` resolves, and a
/// spelling git accepts must not land in the "no such review" negative this
/// exists to remove.
///
/// `Ambiguous` carries the candidates rather than a choice. Two heads under one
/// prefix mean the reporter cannot say which review it performed, and taking
/// the newer one would file a verdict against a commit nobody read.
pub fn resolve_review_head_prefix<'a>(
    recorded: impl IntoIterator<Item = &'a str>,
    prefix: &str,
) -> Result<Option<String>, HeadPrefixError> {
    if prefix.len() < MIN_HEAD_PREFIX
        || prefix.len() > 40
        || !prefix.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(HeadPrefixError::Malformed(format!(
            "head {prefix:?} is not a commit: name between {MIN_HEAD_PREFIX} and 40 hex characters"
        )));
    }
    let prefix = prefix.to_ascii_lowercase();
    let mut matches: Vec<String> = recorded
        .into_iter()
        .filter(|head| head.to_ascii_lowercase().starts_with(&prefix))
        .map(str::to_string)
        .collect();
    matches.sort();
    matches.dedup();
    match matches.len() {
        0 => Ok(None),
        1 => Ok(Some(matches.remove(0))),
        _ => Err(HeadPrefixError::Ambiguous(matches)),
    }
}
