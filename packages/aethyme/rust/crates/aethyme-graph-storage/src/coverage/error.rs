//! Why a coverage artifact is refused.

use std::io;
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum CoverageArtifactError {
    #[error("coverage artifact I/O at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("encode coverage artifact: {0}")]
    Encode(String),
    #[error("decode coverage artifact: {0}")]
    Decode(String),
    #[error("coverage artifact schema {found} is unsupported (expected 1)")]
    UnsupportedSchema { found: u32 },
    #[error("invalid coverage artifact: {0}")]
    Invalid(String),
    #[error("decode unit row {line}: {message}")]
    Unit { line: usize, message: String },
}
