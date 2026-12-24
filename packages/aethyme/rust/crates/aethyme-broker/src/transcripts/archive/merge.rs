//! Merging an archive with what was written since.

use super::*;

impl<'w> Merge<'w> {
    pub(super) fn new(file: &'w File) -> Self {
        Self {
            writer: BufWriter::with_capacity(CHUNK, file),
            archive_hasher: Sha256::new(),
            all_hasher: Sha256::new(),
            archive_bytes: 0,
            total: 0,
            last: None,
        }
    }

    pub(super) fn write(&mut self, bytes: &[u8], from_archive: bool) -> io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        if from_archive {
            self.archive_hasher.update(bytes);
            self.archive_bytes += bytes.len() as u64;
        }
        self.all_hasher.update(bytes);
        self.writer.write_all(bytes)?;
        self.total += bytes.len() as u64;
        self.last = bytes.last().copied();
        Ok(())
    }

    pub(super) fn copy(&mut self, mut reader: impl Read, from_archive: bool) -> io::Result<()> {
        let mut buffer = vec![0u8; CHUNK];
        loop {
            let read = match reader.read(&mut buffer) {
                Ok(0) => return Ok(()),
                Ok(read) => read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            self.write(&buffer[..read], from_archive)?;
        }
    }
}
