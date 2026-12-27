//! Decode a native probe result.

use super::*;

impl SqliteProbeResultV1 {
    pub(super) fn new() -> Self {
        Self {
            abi_version: SQLITE_PROBE_ABI_V1,
            struct_size: std::mem::size_of::<Self>() as u32,
            ..Self::default()
        }
    }

    pub(super) fn metadata(&self, path: &Path, label: &str) -> Result<ProbeMetadata, BrokerError> {
        let uid = u32::try_from(self.uid).map_err(|_| {
            refusal(format!(
                "{label} probe returned an invalid owner: {}",
                path.display()
            ))
        })?;
        let mode = u32::try_from(self.mode).map_err(|_| {
            refusal(format!(
                "{label} probe returned invalid mode metadata: {}",
                path.display()
            ))
        })?;
        Ok(ProbeMetadata {
            device: self.device,
            inode: self.inode,
            size: self.size,
            links: self.links,
            uid,
            mode,
        })
    }
}
