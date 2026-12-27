//! Archive errors and their stable codes.

use super::*;

#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    #[error("{text:?} is not a full Git object id; pin the commit first (pin_commit)")]
    NotAnObjectId { text: String },
    #[error("{oid} is not a commit")]
    NotACommit { oid: String },
    #[error(
        "the repository is a partial clone ({setting}); objects it omits would have to be \
         fetched, which capture never does. Capture from a full clone"
    )]
    PartialClone { setting: String },
    #[error(
        "source {kind} {oid} is {size} bytes; commits and trees over {limit} bytes are refused \
         rather than read into memory"
    )]
    SourceTooLarge {
        oid: String,
        kind: String,
        size: u64,
        limit: u64,
    },
    #[error("archive object {digest} exceeds caller read budget of {limit} bytes")]
    ObjectTooLarge { digest: String, limit: usize },
    #[error("source object {oid} matches its id but is not a well-formed {kind}")]
    MalformedSource { oid: String, kind: &'static str },
    #[error("{revision:?} does not name a commit in this repository")]
    UnknownRevision { revision: String },
    #[error(
        "{} has mode {mode}, which a v0 snapshot cannot retain (submodules and other modes are \
         refused rather than skipped)",
        String::from_utf8_lossy(path)
    )]
    UnsupportedEntry { path: Vec<u8>, mode: String },
    #[error(
        "{} sets {attribute}{}, so a Git checkout would not produce the committed bytes; the \
         archive cannot retain what replay needs",
        String::from_utf8_lossy(path),
        if *from_tree { "" } else { " from this clone's or this user's configuration, not the commit" }
    )]
    UnsupportedFilter {
        path: Vec<u8>,
        attribute: String,
        /// Set by the commit's own `.gitattributes`. Otherwise it comes from
        /// `info/attributes`, `core.attributesFile` or system attributes,
        /// which another clone does not share.
        from_tree: bool,
    },
    #[error("the commit's tree is not a valid v0 snapshot: {0}")]
    InvalidSnapshot(#[from] SourceSnapshotError),
    #[error("source object {oid} is unavailable: {detail}")]
    SourceUnavailable { oid: String, detail: String },
    #[error("source object {oid} did not match its object id while it was copied")]
    SourceMismatch { oid: String },
    #[error("history between {base} and {result} is unavailable: {detail}")]
    HistoryUnavailable {
        base: String,
        result: String,
        detail: String,
    },
    #[error("base {base} is not an ancestor of result {result}")]
    BaseNotAncestor { base: String, result: String },
    #[error("archive object {digest} does not hash to its name; the archive is corrupt")]
    CorruptObject { digest: String },
    #[error("archive object {digest} is missing")]
    MissingObject { digest: String },
    #[error(transparent)]
    SensitiveResponse(#[from] crate::collaboration_sensitive::SensitiveError),
    #[error("snapshot {id} is not retained in this archive")]
    NotRetained { id: String },
    #[error("{} must be absent or an empty directory", path.display())]
    DestinationNotEmpty { path: PathBuf },
    #[error("{} is a symbolic link; name the real directory", path.display())]
    DestinationIsSymlink { path: PathBuf },
    #[error(
        "{} collides with another path on this filesystem (letter case or Unicode \
         composition); materialize on a case-sensitive, non-normalizing filesystem",
        String::from_utf8_lossy(path)
    )]
    MaterializationCollision { path: Vec<u8> },
    #[error("bounded reconstruction {resource} is {observed}, above limit {limit}")]
    ReconstructionLimit {
        resource: &'static str,
        observed: u64,
        limit: u64,
    },
    #[error("git: {detail}")]
    Git { detail: String },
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

impl ArchiveError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotAnObjectId { .. } => "not_an_object_id",
            Self::NotACommit { .. } => "not_a_commit",
            Self::PartialClone { .. } => "partial_clone",
            Self::SourceTooLarge { .. } => "source_too_large",
            Self::ObjectTooLarge { .. } => "object_too_large",
            Self::MalformedSource { .. } => "malformed_source",
            Self::UnknownRevision { .. } => "unknown_revision",
            Self::UnsupportedEntry { .. } => "unsupported_entry",
            Self::UnsupportedFilter { .. } => "unsupported_filter",
            Self::InvalidSnapshot(_) => "invalid_snapshot",
            Self::SourceUnavailable { .. } => "source_unavailable",
            Self::SourceMismatch { .. } => "source_mismatch",
            Self::HistoryUnavailable { .. } => "history_unavailable",
            Self::BaseNotAncestor { .. } => "base_not_ancestor",
            Self::CorruptObject { .. } => "corrupt_object",
            Self::MissingObject { .. } => "missing_object",
            Self::SensitiveResponse(_) => "sensitive_response_quarantined",
            Self::NotRetained { .. } => "not_retained",
            Self::DestinationNotEmpty { .. } => "destination_not_empty",
            Self::DestinationIsSymlink { .. } => "destination_is_symlink",
            Self::MaterializationCollision { .. } => "materialization_collision",
            Self::ReconstructionLimit { .. } => "reconstruction_limit",
            Self::Git { .. } => "git",
            Self::Io { .. } => "io",
            Self::Sqlite(_) => "sqlite",
            Self::State(_) => "state",
        }
    }

    /// The source could not be read completely: retrying later, or from a
    /// fuller clone, may succeed. Distinct from a refusal, which no retry
    /// changes.
    pub fn is_incomplete(&self) -> bool {
        matches!(
            self,
            Self::SourceUnavailable { .. }
                | Self::SourceMismatch { .. }
                | Self::HistoryUnavailable { .. }
                | Self::PartialClone { .. }
                | Self::UnsupportedFilter {
                    from_tree: false,
                    ..
                }
        )
    }
}

pub(super) fn io(path: &Path, source: std::io::Error) -> ArchiveError {
    ArchiveError::Io {
        path: path.to_path_buf(),
        source,
    }
}
