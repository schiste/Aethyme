//! Whether the newest reflog entry is activity.

use super::*;

/// Whether a reflog whose file time is recent holds a recent entry. Fails
/// closed: a read error or an unparsable newest line is activity, and an
/// entry time in the future (clock skew) is too, since it is not before
/// `since`. A recent file with an old newest entry (a bulk rewrite) is not
/// activity and is counted.
pub(super) fn newest_reflog_entry_is_activity(reflog: &Path, since: std::time::SystemTime) -> bool {
    match read_reflog_tail(reflog) {
        ReflogTail::Entry(entry) => {
            let since = since
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_secs());
            if entry >= since {
                return true;
            }
            crate::phase_telemetry::add(
                "checkout_idle_strip_activity_reflog_rewritten_uncorroborated",
                Duration::ZERO,
            );
            false
        }
        ReflogTail::Unproven => {
            crate::phase_telemetry::add(
                "checkout_idle_strip_activity_reflog_unparsable",
                Duration::ZERO,
            );
            true
        }
    }
}

/// Reads at most [`REFLOG_TAIL_BYTES`] from the end of the reflog (never
/// following a link) and parses the committer time of its last line,
/// `<old> <new> <name> <<email>> <epoch> <tz>\t<message>`.
fn read_reflog_tail(reflog: &Path) -> ReflogTail {
    use std::io::{Read as _, Seek as _, SeekFrom};
    use std::os::unix::fs::OpenOptionsExt as _;
    let Ok(mut file) = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(reflog)
    else {
        return ReflogTail::Unproven;
    };
    let Ok(metadata) = file.metadata() else {
        return ReflogTail::Unproven;
    };
    if !metadata.is_file() {
        return ReflogTail::Unproven;
    }
    let length = metadata.len();
    let start = length.saturating_sub(REFLOG_TAIL_BYTES);
    let mut bytes = Vec::new();
    if file.seek(SeekFrom::Start(start)).is_err()
        || file
            .take(REFLOG_TAIL_BYTES)
            .read_to_end(&mut bytes)
            .is_err()
    {
        return ReflogTail::Unproven;
    }
    parse_reflog_tail(&bytes, start == 0)
}

/// The newest entry of `bytes`, the end of a reflog; `whole` when `bytes`
/// begin at the start of the file (so the first line is complete).
pub(super) fn parse_reflog_tail(bytes: &[u8], whole: bool) -> ReflogTail {
    let trimmed = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    let line = match trimmed.iter().rposition(|byte| *byte == b'\n') {
        Some(newline) => &trimmed[newline + 1..],
        // No line break: the line is cut off at the front unless the read
        // began at the start of the file.
        None if whole => trimmed,
        None => return ReflogTail::Unproven,
    };
    let Some(header) = line
        .iter()
        .position(|byte| *byte == b'\t')
        .map(|tab| &line[..tab])
    else {
        return ReflogTail::Unproven;
    };
    let Ok(header) = std::str::from_utf8(header) else {
        return ReflogTail::Unproven;
    };
    let mut fields = header.rsplit(' ');
    let (Some(zone), Some(epoch)) = (fields.next(), fields.next()) else {
        return ReflogTail::Unproven;
    };
    let zone_ok = zone.len() == 5
        && zone.starts_with(['+', '-'])
        && zone[1..].bytes().all(|byte| byte.is_ascii_digit());
    match epoch.parse::<u64>() {
        Ok(epoch) if zone_ok => ReflogTail::Entry(epoch),
        _ => ReflogTail::Unproven,
    }
}
