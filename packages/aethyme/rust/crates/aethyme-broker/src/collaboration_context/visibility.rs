//! What a reader may see, and context errors.

use super::*;

impl Visibility for LocalProject {
    fn name(&self) -> &str {
        "local_project"
    }

    fn epoch(&self) -> u64 {
        0
    }

    fn visible(&self, _contribution: &str) -> bool {
        true
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ContextError {
    #[error(
        "context budget {budget:?} is out of range: items 1-{MAX_ITEMS_LIMIT}, brief tokens up to \
         {MAX_BRIEF_TOKENS_LIMIT}, matched paths 1-{MAX_MATCHED_PATHS_LIMIT}, bytes 1024-{MAX_BYTES_LIMIT}"
    )]
    BudgetOutOfRange { budget: Budget },
    #[error(
        "the request is too large: at most {MAX_SCOPE_PATHS} scope paths of at most \
         {MAX_SCOPE_PATH_BYTES} bytes and {MAX_ANALYSIS_ENVELOPES} analysis envelopes"
    )]
    RequestTooLarge,
    #[error(
        "even an empty result is {needed} bytes, over the {max_bytes}-byte budget; raise max_bytes \
         or narrow the scope"
    )]
    BudgetTooSmall { needed: usize, max_bytes: usize },
    #[error("scope path {path:?} must be a non-empty relative path without NUL, '.' or '..'")]
    InvalidScopePath { path: String },
    #[error("the scope is empty; name at least one path")]
    EmptyScope,
    #[error("contribution {id} is not retained in this store")]
    NotRetained { id: String },
    #[error("the brief is invalid: {0}")]
    InvalidBrief(String),
    #[error("immutable revision identity: {0}")]
    RevisionIdentity(String),
    #[error(transparent)]
    ImmutableRevision(#[from] crate::collaboration_identity_store::IdentityStoreError),
    #[error(transparent)]
    Archive(#[from] ArchiveError),
    #[error(transparent)]
    State(#[from] CollaborationStateError),
    #[error("collaboration state: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

impl ContextError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::BudgetOutOfRange { .. } => "budget_out_of_range",
            Self::RequestTooLarge => "request_too_large",
            Self::BudgetTooSmall { .. } => "budget_too_small",
            Self::InvalidScopePath { .. } => "invalid_scope_path",
            Self::EmptyScope => "empty_scope",
            Self::NotRetained { .. } => "not_retained",
            Self::InvalidBrief(_) => "invalid_brief",
            Self::RevisionIdentity(_) => "revision_identity",
            Self::ImmutableRevision(error) => error.code(),
            Self::Archive(error) => error.code(),
            Self::State(error) => error.code(),
            Self::Sqlite(_) => "sqlite",
        }
    }
}
