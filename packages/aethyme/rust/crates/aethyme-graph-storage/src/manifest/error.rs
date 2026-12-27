//! Why a manifest cannot be built, read or written.

use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum GraphManifestError {
    #[error("graph manifest I/O at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("graph manifest Git inspection failed: {0}")]
    Git(String),
    #[error("graph manifest encountered an invalid Git tree record")]
    InvalidGitTree,
    #[error("graph manifest path is outside the repository: {0}")]
    OutsideRepository(PathBuf),
    #[error("graph manifest path is not UTF-8: {0}")]
    NonUtf8Path(PathBuf),
    #[error("graph manifest output is not a regular file: {0}")]
    NonRegularPath(PathBuf),
    #[error("encode graph manifest: {0}")]
    Encode(String),
    #[error("decode graph manifest: {0}")]
    Decode(String),
    #[error("unsupported graph manifest schema {0}")]
    UnsupportedSchema(u32),
}
