//! Why bootstrapping or reading the engine pin fails.

use std::io;

#[derive(Debug)]
pub enum BootstrapError {
    EmptyEngineVersion,
    Io(io::Error),
}

impl std::fmt::Display for BootstrapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyEngineVersion => f.write_str("bootstrap: engine_version must not be empty"),
            Self::Io(e) => write!(f, "bootstrap I/O: {e}"),
        }
    }
}

impl std::error::Error for BootstrapError {}

#[derive(Debug)]
pub enum EngineVersionReadError {
    Empty,
    Io(io::Error),
}

impl std::fmt::Display for EngineVersionReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => f.write_str("engine-version file is empty after trimming"),
            Self::Io(e) => write!(f, "engine-version read I/O: {e}"),
        }
    }
}

impl std::error::Error for EngineVersionReadError {}
