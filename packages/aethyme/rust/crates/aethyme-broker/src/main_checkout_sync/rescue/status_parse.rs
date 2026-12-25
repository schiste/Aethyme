//! Exit codes and parsing Git status.

use super::*;

/// The stable process exit code of a finished report.
pub(crate) fn exit_code(report: &RescueReport) -> u8 {
    match report.outcome {
        "refused" => crate::exit_status::REFUSED,
        "interrupted" => crate::exit_status::FAILED,
        _ => crate::exit_status::SUCCESS,
    }
}

pub(super) fn parse_status(bytes: &[u8]) -> Outcome<Status> {
    let mut status = Status::default();
    let mut fields = bytes.split(|byte| *byte == 0).filter(|f| !f.is_empty());
    while let Some(field) = fields.next() {
        if field.len() < 4 {
            return Err(Refusal::new("inspection_failed", "unreadable git status"));
        }
        let (x, y) = (field[0], field[1]);
        let path = std::str::from_utf8(&field[3..])
            .map_err(|_| {
                Refusal::new(
                    "unsupported_path",
                    "a path name is not valid UTF-8, which this command does not handle",
                )
            })?
            .to_string();
        // A rename or copy carries its origin as the next field.
        if matches!(x, b'R' | b'C') || matches!(y, b'R' | b'C') {
            fields.next();
        }
        match (x, y) {
            (b'?', b'?') => status.untracked.push(path),
            (b'!', b'!') => {}
            (b'U', _) | (_, b'U') | (b'A', b'A') | (b'D', b'D') => status.unmerged.push(path),
            _ => {
                if x != b' ' {
                    status.staged.push(path.clone());
                }
                if y != b' ' {
                    status.unstaged.push(path);
                }
            }
        }
    }
    Ok(status)
}

/// Untracked entries the rescue never saves or removes: the broker's own
/// state and anything else under `.aethyme/`.
pub(super) fn is_runtime_untracked(path: &str) -> bool {
    path == ".aethyme" || path.starts_with(".aethyme/") || is_broker_owned_path(path)
}
