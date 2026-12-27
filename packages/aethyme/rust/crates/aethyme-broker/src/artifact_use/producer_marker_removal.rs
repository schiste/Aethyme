//! Writing and removing the marker file of a producer.

use super::*;

impl ArtifactUseProducer {
    pub(super) fn persist_marker(&mut self) -> io::Result<()> {
        self.locations.require_unchanged()?;
        super::super::verify_named_lock_file(&self.marker_path, &self.marker_file)?;
        let bytes = serde_json::to_vec(&self.marker)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        if bytes.len() as u64 > MAX_MARKER_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "artifact-use marker exceeds its bounded record size",
            ));
        }
        self.marker_file.set_len(0)?;
        self.marker_file.seek(SeekFrom::Start(0))?;
        self.marker_file.write_all(&bytes)?;
        self.marker_file.sync_all()?;
        sync_directory(&self.locations.marker_dir)
    }

    pub(super) fn remove_marker(&mut self) -> io::Result<()> {
        if self.marker_removed {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "artifact-use marker was already removed",
            ));
        }
        self.locations.require_unchanged()?;
        super::super::verify_named_lock_file(&self.marker_path, &self.marker_file)?;
        fs::remove_file(&self.marker_path)?;
        self.marker_removed = true;
        sync_directory(&self.locations.marker_dir)
    }
}
