//! Copying an object body.

use super::*;

impl ObjectReader {
    /// Stream the body of the object just requested into `sink`, checking it
    /// against `oid`. Returns the content SHA-256.
    pub(super) fn copy_body(
        &mut self,
        oid: &str,
        kind: &str,
        size: u64,
        sink: &mut dyn Write,
    ) -> Result<[u8; 32], ArchiveError> {
        let mut git_hash = GitHasher::new(self.format, kind, size);
        let mut content_hash = Sha256::new();
        let mut remaining = size;
        let mut buffer = vec![0; 64 * 1024];
        while remaining > 0 {
            let want = buffer
                .len()
                .min(usize::try_from(remaining).unwrap_or(usize::MAX));
            let read = self
                .stdout
                .read(&mut buffer[..want])
                .map_err(|e| self.pipe_error(e))?;
            if read == 0 {
                return Err(ArchiveError::SourceUnavailable {
                    oid: oid.to_string(),
                    detail: "git stopped before the end of the object".into(),
                });
            }
            git_hash.update(&buffer[..read]);
            content_hash.update(&buffer[..read]);
            sink.write_all(&buffer[..read])
                .map_err(|source| ArchiveError::Io {
                    path: PathBuf::from("<archive temporary>"),
                    source,
                })?;
            remaining -= read as u64;
        }
        let mut newline = [0; 1];
        self.stdout
            .read_exact(&mut newline)
            .map_err(|e| self.pipe_error(e))?;
        if git_hash.hex() != oid {
            return Err(ArchiveError::SourceMismatch {
                oid: oid.to_string(),
            });
        }
        Ok(content_hash.finalize().into())
    }

    /// Read a commit or tree whole. The size comes from the repository, so
    /// it is capped before anything is allocated: a crafted multi-gigabyte
    /// object must be a refusal, not an out-of-memory abort.
    pub(super) fn read_whole(&mut self, oid: &str) -> Result<(String, Vec<u8>), ArchiveError> {
        let Some((kind, size)) = self.request(oid)? else {
            return Err(ArchiveError::SourceUnavailable {
                oid: oid.to_string(),
                detail: "missing from the repository".into(),
            });
        };
        if size > MAX_METADATA_OBJECT_BYTES {
            return Err(ArchiveError::SourceTooLarge {
                oid: oid.to_string(),
                kind,
                size,
                limit: MAX_METADATA_OBJECT_BYTES,
            });
        }
        let mut bytes = Vec::new();
        self.copy_body(oid, &kind, size, &mut bytes)?;
        Ok((kind, bytes))
    }
}

impl Drop for ObjectReader {
    fn drop(&mut self) {
        // The reader is finished or failed; stop Git and reap it so no
        // process outlives the capture. Nothing read depends on this.
        crate::warn_unrecorded("stop the git object reader", self.child.kill());
        crate::warn_unrecorded("reap the git object reader", self.child.wait());
    }
}
