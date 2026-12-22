use super::*;
use std::io::{Seek, SeekFrom};

pub(in crate::initiative) fn put(
    scratch: &Path,
    dir: &Path,
    mut source: impl Read,
    limit: u64,
) -> io::Result<(String, u64)> {
    let mut stage = tempfile::tempfile_in(scratch)?;
    let mut digest = Sha256::new();
    let mut bytes = 0u64;
    let mut buffer = [0; 16384];
    loop {
        let n = source.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        bytes = bytes
            .checked_add(n as u64)
            .filter(|n| *n <= limit)
            .ok_or_else(|| io::Error::other("artifact exceeds policy"))?;
        digest.update(&buffer[..n]);
        stage.write_all(&buffer[..n])?;
    }
    let id = format!("{:x}", digest.finalize());
    let path = dir.join(&id);
    if !path.try_exists()? {
        stage.seek(SeekFrom::Start(0))?;
        let mut pending = tempfile::NamedTempFile::new_in(dir)?;
        io::copy(&mut stage, &mut pending)?;
        pending.as_file().sync_all()?;
        match pending.persist_noclobber(&path) {
            Ok(_) => {}
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.error),
        }
        #[cfg(unix)]
        File::open(dir)?.sync_all()?;
    }
    verify(dir, &id, bytes, io::sink())?;
    Ok((id, bytes))
}

fn verify(dir: &Path, id: &str, bytes: u64, mut sink: impl Write) -> io::Result<()> {
    if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(io::Error::other("invalid artifact digest"));
    }
    let path = dir.join(id);
    let meta = fs::symlink_metadata(&path)?;
    if !meta.is_file() || meta.len() != bytes {
        return Err(io::Error::other("artifact type or size mismatch"));
    }
    let mut reader = File::open(path)?.take(bytes.saturating_add(1));
    let mut digest = Sha256::new();
    let mut buffer = [0; 16384];
    let mut total = 0;
    loop {
        let n = reader.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        digest.update(&buffer[..n]);
        sink.write_all(&buffer[..n])?;
    }
    if total != bytes || format!("{:x}", digest.finalize()) != id {
        return Err(io::Error::other("artifact integrity failure"));
    }
    Ok(())
}

pub(in crate::initiative) fn read(dir: &Path, item: &Artifact, limit: u64) -> io::Result<Vec<u8>> {
    if item.bytes > limit {
        return Err(io::Error::other("explicit read exceeds budget"));
    }
    let mut result = Vec::new();
    verify(dir, &item.sha256, item.bytes, &mut result)?;
    Ok(result)
}
