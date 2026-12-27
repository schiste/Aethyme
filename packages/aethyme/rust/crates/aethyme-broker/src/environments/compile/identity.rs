//! Environment identifiers and default profile.

use super::{CompileError, EnvironmentOwner};
use crate::environments::spec::EnvironmentsFile;
use sha2::{Digest, Sha256};

impl EnvironmentOwner {
    fn identity(&self) -> String {
        match self {
            Self::Worktree { fingerprint } => format!("worktree:{fingerprint}"),
            Self::Ref { name } => format!("ref:{name}"),
        }
    }
}

impl std::fmt::Display for CompileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownProfile(name) => write!(f, "profile {name:?} is not declared"),
            Self::Invalid => f.write_str("the environments file has validation errors"),
        }
    }
}

/// `env-<12 hex>`: stable for one (repository, owner, profile), so the
/// namespace and ports survive park, wake and supervisor restarts.
pub fn environment_id(repository: &str, owner: &EnvironmentOwner, profile: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(b"aethyme-environment-id/v1\0");
    for part in [repository, &owner.identity(), profile] {
        digest.update(part.as_bytes());
        digest.update(b"\0");
    }
    format!("env-{}", &format!("{:x}", digest.finalize())[..12])
}

/// The profile name the file selects when none is given.
pub fn default_profile_name(file: &EnvironmentsFile) -> Option<&str> {
    file.default_profile
        .as_deref()
        .or_else(|| file.profiles.first().map(|p| p.name.as_str()))
}
