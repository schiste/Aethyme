//! Opt-out, interval and the host-wide claim.

use super::*;

pub fn opted_out(value: Option<&str>) -> bool {
    value.is_some_and(|value| matches!(value.trim(), "0" | "off" | "false" | "no"))
}

pub fn interval_seconds(value: Option<&str>) -> i64 {
    value
        .and_then(|raw| raw.trim().parse::<i64>().ok())
        .map_or(DEFAULT_INTERVAL_SECONDS, |seconds| {
            seconds.max(MINIMUM_INTERVAL_SECONDS)
        })
}

/// Take the host-wide claim in `directory` when `interval_seconds` have passed
/// since the last one.
///
/// The decision is made while holding an exclusive lock on the claim file, so
/// two processes cannot both pass. An unreadable or unwritable claim file
/// refuses: a check that cannot be throttled must not run at every command.
/// A claim stamped in the future (the clock moved backwards) counts as expired.
pub fn claim_check(directory: &Path, now_unix_ms: i64, interval_seconds: i64) -> bool {
    if std::fs::create_dir_all(directory).is_err() {
        return false;
    }
    let Ok(mut file) = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join(CLAIM_FILENAME))
    else {
        return false;
    };
    if file.try_lock().is_err() {
        return false;
    }
    let mut raw = String::new();
    if (&file).take(64).read_to_string(&mut raw).is_err() {
        return false;
    }
    if let Ok(last) = raw.trim().parse::<i64>() {
        let elapsed_ms = now_unix_ms - last;
        if (0..interval_seconds * 1000).contains(&elapsed_ms) {
            return false;
        }
    }
    file.set_len(0).is_ok()
        && file.seek(SeekFrom::Start(0)).is_ok()
        && file.write_all(now_unix_ms.to_string().as_bytes()).is_ok()
}
