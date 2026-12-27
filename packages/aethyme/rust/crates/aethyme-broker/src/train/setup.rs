//! Train size, lock, identifier and timing.

use super::*;

pub(super) fn configured_train_size(root: &Path) -> usize {
    crate::config_source::read_config_toml(&root.join(".aethyme"), "config")
        .ok()
        .flatten()
        .and_then(|(_, text)| text.parse::<toml::Value>().ok())
        .and_then(|value| value.get("train")?.get("max_size")?.as_integer())
        .and_then(|size| usize::try_from(size).ok())
        .filter(|size| *size > 0)
        .unwrap_or(8)
}

pub(super) fn integration_train_lock(root: &Path) -> Result<File, BrokerOpError> {
    let run_dir = root.join(".aethyme/run");
    std::fs::create_dir_all(&run_dir).map_err(|error| train_refused(error.to_string()))?;
    let lock = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(run_dir.join("integration-train.lock"))
        .map_err(|error| train_refused(error.to_string()))?;
    match lock.try_lock() {
        Ok(()) => Ok(lock),
        Err(std::fs::TryLockError::WouldBlock) => Err(train_refused(
            "another integration train is already being assembled; retry after it completes",
        )),
        Err(std::fs::TryLockError::Error(error)) => Err(train_refused(error.to_string())),
    }
}

pub(super) fn new_train_id() -> String {
    let timestamp = crate::audit::format_utc_ms(crate::audit::utc_now_ms());
    let date = timestamp.get(..10).unwrap_or("1970-01-01").replace('-', "");
    let time = timestamp.get(11..19).unwrap_or("00:00:00").replace(':', "");
    let nonce = NEXT_TRAIN_ID.fetch_add(1, Ordering::Relaxed);
    let entropy = (crate::audit::utc_now_ms() as u64)
        ^ (u64::from(std::process::id()) << 19)
        ^ nonce.wrapping_mul(0x9e37_79b9);
    format!("train-{date}-{time}-{:08x}", entropy & 0xffff_ffff)
}

pub(super) fn elapsed_ms(started: Instant) -> i64 {
    i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX)
}
