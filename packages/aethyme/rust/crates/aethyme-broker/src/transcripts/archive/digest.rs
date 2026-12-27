//! Digests and compression of transcript bytes.

use super::*;

pub(super) fn hex(digest: &[u8]) -> String {
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Length and SHA-256 of everything `reader` yields.
pub(super) fn digest_reader(mut reader: impl Read, pacer: &mut Pacer) -> io::Result<(u64, String)> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; CHUNK];
    let mut total = 0u64;
    loop {
        let read = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        hasher.update(&buffer[..read]);
        total += read as u64;
        pacer.consume(read as u64);
    }
    Ok((total, hex(&hasher.finalize())))
}

/// Length and SHA-256 of what an open zstd file decompresses to. Paced on
/// the compressed bytes read from disk, which is the I/O the pacing bounds;
/// the decoded stream (about five times larger) is hashed in full but not
/// paced again.
pub(super) fn digest_compressed(file: File, pacer: &mut Pacer) -> io::Result<(u64, String)> {
    let paced = PacedReader { inner: file, pacer };
    digest_reader(
        zstd::stream::read::Decoder::new(paced)?,
        &mut Pacer::new(None),
    )
}

/// Stream `source` through zstd into `temporary`, returning the bytes read
/// and their SHA-256. The temporary file is on stable storage before this
/// returns.
pub(super) fn compress_into(
    source: File,
    temporary: &File,
    pacer: &mut Pacer,
) -> io::Result<(u64, String)> {
    let mut reader = BufReader::with_capacity(CHUNK, source);
    let mut encoder =
        zstd::stream::write::Encoder::new(BufWriter::with_capacity(CHUNK, temporary), ZSTD_LEVEL)?;
    encoder.include_checksum(true)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; CHUNK];
    let mut total = 0u64;
    loop {
        let read = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        hasher.update(&buffer[..read]);
        encoder.write_all(&buffer[..read])?;
        total += read as u64;
        pacer.consume(read as u64);
    }
    let mut writer = encoder.finish()?;
    writer.flush()?;
    drop(writer);
    safe_fs::full_sync(temporary.as_raw_fd())?;
    Ok((total, hex(&hasher.finalize())))
}
