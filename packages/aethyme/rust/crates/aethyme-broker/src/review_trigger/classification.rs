//! Reading a commit's classification trailers.

use super::*;

/// The line indexes of the commit's trailer block: its final paragraph, when
/// every line is `Key: value` (a key without whitespace) or a continuation
/// line, and it is not the subject paragraph. Empty otherwise.
fn trailer_block_lines(message: &str) -> std::ops::Range<usize> {
    let lines: Vec<&str> = message.lines().collect();
    let Some(last) = lines.iter().rposition(|line| !line.trim().is_empty()) else {
        return 0..0;
    };
    let start = lines[..=last]
        .iter()
        .rposition(|line| line.trim().is_empty())
        .map_or(0, |blank| blank + 1);
    if start == 0 {
        return 0..0;
    }
    let is_trailer = |line: &&str| {
        if line.starts_with([' ', '\t']) {
            return true;
        }
        line.split_once(':')
            .is_some_and(|(key, _)| !key.is_empty() && !key.contains(char::is_whitespace))
    };
    if lines[start].starts_with([' ', '\t']) || !lines[start..=last].iter().all(is_trailer) {
        return 0..0;
    }
    start..last + 1
}

/// Order the known risk words. An unrecognised word ranks above `low` but below
/// `high`, so a typo escalates rather than silently downgrading.
pub(crate) fn risk_rank(risk: &str) -> u8 {
    match risk.trim().to_ascii_lowercase().as_str() {
        "none" => 0,
        "low" => 1,
        "high" | "critical" => 3,
        _ => 2,
    }
}

/// Read `Area:` / `Surface:` / `Risk:` / `Review:` trailers from one commit
/// message.
///
/// Deliberately lenient. These ride a message whose real job is
/// `Problem`/`Decision`/`Rationale`/`Validation`, and a change that fails to
/// parse must not fail a commit -- an unreadable trailer yields no
/// classification, which falls back to the path-derived floor and reviews
/// *more*, not less.
///
/// Trailers are read from anywhere in the body rather than only a trailing
/// block, because the structured sections above them already break git's
/// "last paragraph" trailer convention. `Boundary-Exempt:` is the exception:
/// it switches an enforcement off, so only the commit's final paragraph of
/// `Key: value` lines counts, never a line quoted in the body or in prose.
pub fn parse_classification(message: &str) -> CommitClassification {
    let mut parsed = CommitClassification::default();
    let trailer_block = trailer_block_lines(message);
    for (index, line) in message.lines().enumerate() {
        let line = line.trim();
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        // A key with whitespace is prose containing a colon, not a trailer.
        let key = key.trim().to_ascii_lowercase();
        if key.is_empty() || key.contains(char::is_whitespace) {
            continue;
        }
        let values = || {
            value
                .split(',')
                .map(|item| item.trim().to_ascii_lowercase())
                .filter(|item| !item.is_empty())
        };
        match key.as_str() {
            TRAILER_AREA => parsed.areas.extend(values()),
            TRAILER_SURFACE => parsed.surfaces.extend(values()),
            TRAILER_REVIEW => parsed.requested.extend(values()),
            crate::boundaries::BOUNDARY_EXEMPT_TRAILER => {
                let reason = value.trim();
                if trailer_block.contains(&index)
                    && parsed.boundary_exempt.is_none()
                    && !reason.is_empty()
                {
                    parsed.boundary_exempt = Some(reason.to_string());
                }
            }
            TRAILER_MODEL => {
                // First declaration wins, the same way it does across commits
                // in `merge`. A message naming two models still has one author
                // and one first claim; letting the last line win would make
                // the answer depend on where in the body a trailer was added.
                if parsed.model.is_none() {
                    parsed.model = values().next();
                }
            }
            TRAILER_RISK => {
                if let Some(risk) = values().next() {
                    parsed.risk = Some(match parsed.risk.take() {
                        Some(current) if risk_rank(&current) >= risk_rank(&risk) => current,
                        _ => risk,
                    });
                }
            }
            _ => {}
        }
    }
    parsed
}
