//! The logical identity of a cache subject.

use super::*;

/// Complete logical identity for a future native cache. It is diagnostic only:
/// the first authoritative profile always performs a new check.
#[derive(Debug, Serialize)]
pub struct CacheSubject<'a> {
    pub execution: &'a str,
    pub artifact: &'a str,
    pub producer: &'a str,
    pub producer_generation: u64,
    pub policy: &'a str,
    pub harness: &'a str,
    pub collection: &'a str,
    pub authority_epoch: &'a str,
    pub target_revision: &'a str,
    pub result_class: &'a str,
}

impl CacheSubject<'_> {
    pub fn key(&self) -> Result<String, ResourceError> {
        Ok(format!(
            "sha256:{}",
            ObjectDigest::of(&serde_json::to_vec(&serde_json::to_value(self)?)?).hex()
        ))
    }

    pub fn reuse(&self) -> Result<(), ResourceError> {
        Err(ResourceError::CacheDisabled)
    }
}
