use super::*;

/// `ps -o <column>= -p <pid>` under the C locale (so dates compare across
/// processes), within [`PS_TIMEOUT`]; `None` when it fails or takes longer.
pub(super) fn ps_column(column: &str, pid: u32) -> Option<String> {
    let mut child = Command::new(crate::system_programs::ps())
        .args(["-o", &format!("{column}="), "-p", &pid.to_string()])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + PS_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            _ => {
                let _killed = child.kill();
                let _reaped = child.wait();
                return None;
            }
        }
    }
    let mut text = String::new();
    std::io::Read::read_to_string(child.stdout.as_mut()?, &mut text).ok()?;
    let text = text.trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// A process's start time as `ps` prints it, to tell a recorded upstream
/// from an unrelated process that later got the same pid.
pub(crate) fn process_start(pid: u32) -> Option<String> {
    ps_column("lstart", pid)
}

pub(crate) fn write_record(
    directory: &Path,
    name: &str,
    record: &UpstreamRecord,
) -> io::Result<PathBuf> {
    let records = directory.join(RECORDS_DIRECTORY);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&records)?;
    let path = records.join(format!("{name}.json"));
    let mut temporary = tempfile::NamedTempFile::new_in(&records)?;
    temporary.write_all(&serde_json::to_vec(record).map_err(io::Error::other)?)?;
    temporary.persist(&path).map_err(|error| error.error)?;
    Ok(path)
}
