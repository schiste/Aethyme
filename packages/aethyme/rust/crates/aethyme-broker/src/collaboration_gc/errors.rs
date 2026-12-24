//! Collection errors and their stable codes.

use super::*;

#[derive(Debug, thiserror::Error)]
pub enum GcError {
    #[error(transparent)]
    Authority(#[from] crate::local_authority::AuthorityError),
    #[error("the archive is in use by a capture, recovery or reader; apply again when they finish")]
    ArchiveInUse,
    #[error("bounded identity proof closure exceeds {MAX_IDENTITY_REVISIONS} revisions")]
    IdentityReplayLimit,
    #[error("bounded identity root discovery exceeds {MAX_IDENTITY_ROOTS} roots")]
    IdentityRootLimit,
    #[error("bounded identity snapshot discovery exceeds its manifest byte budget")]
    IdentityManifestLimit,
    #[error("reclamation is blocked: {}", .0.iter().map(|b| format!("{} ({})", b.kind, b.detail)).collect::<Vec<_>>().join("; "))]
    Blocked(Vec<GcBlocker>),
    #[error("no recorded plan {digest}; run plan and confirm the digest it prints")]
    UnknownPlan { digest: String },
    #[error("plan {digest} is older than a day; run plan again")]
    StalePlan { digest: String },
    #[error("{what} is not retained, so it cannot be leased or pinned")]
    NotRetained { what: String },
    #[error("holder must be 1-200 bytes")]
    InvalidHolder,
    #[error(
        "a grace period of {grace_ms} ms is shorter than a plan's lifetime ({PLAN_TTL_MS} ms); \
         an object a plan names could be reused and still look old at apply"
    )]
    InvalidGrace { grace_ms: i64 },
    #[error(
        "{} is not a real directory; reclamation never follows a link out of the store",
        path.display()
    )]
    SymlinkedPath { path: PathBuf },
    #[cfg(test)]
    #[error("injected fault after {0} moves")]
    Injected(usize),
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("collaboration state: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    State(#[from] CollaborationStateError),
}

impl GcError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Authority(crate::local_authority::AuthorityError::Frozen) => "authority_frozen",
            Self::Authority(crate::local_authority::AuthorityError::Stale) => "authority_stale",
            Self::Authority(_) => "authority_unavailable",
            Self::ArchiveInUse => "archive_in_use",
            Self::IdentityReplayLimit => "identity_replay_limit",
            Self::IdentityRootLimit => "identity_root_limit",
            Self::IdentityManifestLimit => "identity_manifest_limit",
            Self::Blocked(_) => "blocked",
            Self::UnknownPlan { .. } => "unknown_plan",
            Self::StalePlan { .. } => "stale_plan",
            Self::NotRetained { .. } => "not_retained",
            Self::InvalidHolder => "invalid_holder",
            Self::InvalidGrace { .. } => "invalid_grace",
            Self::SymlinkedPath { .. } => "symlinked_path",
            #[cfg(test)]
            Self::Injected(_) => "injected",
            Self::Io { .. } => "io",
            Self::Sqlite(_) => "sqlite",
            Self::State(_) => "state",
        }
    }
}

pub(super) fn io(path: &Path, source: std::io::Error) -> GcError {
    GcError::Io {
        path: path.to_path_buf(),
        source,
    }
}
