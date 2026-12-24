//! Appending events to the JSONL sink.

use super::*;

impl EventSinkConfig {
    fn load(repository_root: &Path) -> Self {
        let max_bytes =
            crate::config_source::read_config_toml(&repository_root.join(".aethyme"), "config")
                .ok()
                .flatten()
                .and_then(|(_, text)| text.parse::<toml::Value>().ok())
                .and_then(|value| {
                    value
                        .get("telemetry")?
                        .get("events_rotation_bytes")?
                        .as_integer()
                })
                .and_then(|value| u64::try_from(value).ok())
                .filter(|value| *value >= 1_024)
                .unwrap_or(16 * 1024 * 1024);
        Self { max_bytes }
    }
}

/// Append one complete JSON object under a host-local lock. Rotation renames
/// the old file; it never rewrites or prunes recorded event lines.
pub(crate) fn append_jsonl_event(repository_root: &Path, event: &BrokerEvent) -> io::Result<()> {
    let directory = repository_root.join(".aethyme/telemetry");
    fs::create_dir_all(&directory)?;
    let _lock = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(directory.join(".events.lock"))?;
    _lock.lock()?;

    let active = directory.join("events.jsonl");
    if cursor_at_least(&directory, event.event_id)? {
        return Ok(());
    }

    let mut line = serde_json::to_vec(event).map_err(io::Error::other)?;
    line.push(b'\n');
    if finish_interrupted_append(&active, &line)? {
        return write_cursor(&directory, event.event_id);
    }
    let append_timestamp = format_utc_ms(utc_now_ms());
    let append_day = parse_utc_ms(&append_timestamp)
        .unwrap_or_default()
        .div_euclid(86_400_000);
    let rotate = fs::metadata(&active)
        .map(|metadata| {
            let size_limit = metadata.len().saturating_add(line.len() as u64)
                > EventSinkConfig::load(repository_root).max_bytes;
            let old_day = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|time| i64::try_from(time.as_secs() / 86_400).unwrap_or(i64::MAX));
            size_limit || old_day.is_some_and(|old| old != append_day)
        })
        .unwrap_or(false);
    if rotate && fs::metadata(&active).is_ok_and(|metadata| metadata.len() > 0) {
        rotate_active_file(
            &directory,
            &active,
            append_timestamp.get(..10).unwrap_or("unknown"),
        )?;
    }

    let file = OpenOptions::new().create(true).append(true).open(&active)?;
    let mut writer = BufWriter::new(file);
    writer.write_all(&line)?;
    writer.flush()?;
    writer.get_ref().sync_data()?;
    write_cursor(&directory, event.event_id)
}

/// Recover a write that reached the log before the cursor was advanced.
/// Inspect at most one event's worth of bytes and preserve all existing bytes.
fn finish_interrupted_append(active: &Path, line: &[u8]) -> io::Result<bool> {
    let mut file = match OpenOptions::new().read(true).append(true).open(active) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let file_size = file.metadata()?.len();
    let start = file_size.saturating_sub(line.len() as u64 + 1);
    file.seek(SeekFrom::Start(start))?;
    let mut suffix = vec![0; (file_size - start) as usize];
    file.read_exact(&mut suffix)?;
    if suffix.ends_with(line) {
        let boundary = suffix.len() - line.len();
        if (boundary == 0 && start == 0) || (boundary > 0 && suffix[boundary - 1] == b'\n') {
            file.sync_data()?;
            return Ok(true);
        }
    }
    if suffix.is_empty() || suffix.ends_with(b"\n") {
        return Ok(false);
    }

    let fragment = match suffix.iter().rposition(|byte| *byte == b'\n') {
        Some(index) => &suffix[index + 1..],
        None if start == 0 => suffix.as_slice(),
        None => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "incomplete JSONL event exceeds the next outbox record",
            ));
        }
    };
    let remaining = line.strip_prefix(fragment).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "incomplete JSONL event does not match the next outbox record",
        )
    })?;
    file.write_all(remaining)?;
    file.sync_data()?;
    Ok(true)
}
