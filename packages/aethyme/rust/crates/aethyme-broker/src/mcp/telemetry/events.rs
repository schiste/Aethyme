use super::*;

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

pub(super) fn ensure_private_directory(directory: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)
}

/// Append one event; trim the file when it has grown past the limit.
pub fn append(directory: &Path, event: &Event) -> std::io::Result<()> {
    ensure_private_directory(directory)?;
    let path = directory.join(EVENTS_FILE);
    let mut line = serde_json::to_vec(event).map_err(std::io::Error::other)?;
    line.push(b'\n');
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)?;
    // One write per line: appends from concurrent connects do not interleave.
    file.write_all(&line)?;
    if file.metadata()?.len() > MAX_EVENTS_BYTES {
        trim(directory, &path)?;
    }
    Ok(())
}

pub(super) fn trim(directory: &Path, path: &Path) -> std::io::Result<()> {
    let text = std::fs::read_to_string(path)?;
    let lines: Vec<&str> = text.lines().collect();
    let kept = &lines[lines.len().saturating_sub(KEEP_EVENTS)..];
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    for line in kept {
        temporary.write_all(line.as_bytes())?;
        temporary.write_all(b"\n")?;
    }
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}
