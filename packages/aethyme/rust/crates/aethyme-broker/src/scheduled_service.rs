//! Shared identity and launchctl mechanics for reviewed per-user services.
//!
//! Plans, manifests, units, and health records remain purpose-specific so an
//! existing service's serialized contract is not changed by another service.

use sha2::{Digest, Sha256};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

mod binary_digest;
mod programs;
mod rendering;

pub(crate) use binary_digest::binary_digest;
#[cfg(test)]
pub(crate) use binary_digest::binary_digest_with_hook;
pub(crate) use programs::absolute_directory;
pub(crate) use programs::executable;
use programs::same_identity;
pub(crate) use rendering::digest;
pub(crate) use rendering::text;
pub(crate) use rendering::xml;

pub(crate) const MAX_BINARY_BYTES: u64 = 256 * 1024 * 1024;

pub(crate) fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}

/// A single bounded launchctl call. Service-specific code interprets
/// `Refused`; an unknown outcome is never retried blindly.
pub(crate) mod launchd;
