//! Building, searching and serializing a map.

use super::{ImportMap, MAIN_GRAPH_SCHEMA_VERSION, MainGraphError};

impl ImportMap {
    pub fn empty() -> Self {
        Self {
            schema: MAIN_GRAPH_SCHEMA_VERSION,
            config_fingerprint: String::new(),
            files: Vec::new(),
            config_blobs: Vec::new(),
        }
    }

    pub fn file_index(&self, path: &str) -> Option<usize> {
        self.files
            .binary_search_by(|file| file.path.as_str().cmp(path))
            .ok()
    }

    pub fn encode(&self) -> Result<Vec<u8>, MainGraphError> {
        crate::import_map_codec::encode(self)
    }

    /// Decode a map written by [`ImportMap::encode`]; any other layout or
    /// schema is an error, so the caller rebuilds rather than misreads.
    pub fn decode(bytes: &[u8]) -> Result<Self, MainGraphError> {
        crate::import_map_codec::decode(bytes)
    }
}
