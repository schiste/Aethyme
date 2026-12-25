//! The names reads and fallbacks are recorded under.

use super::*;

impl ReadKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::ResolveCommit => "resolve_commit",
            Self::HeadCommit => "head_commit",
            Self::CommitTree => "commit_tree",
            Self::IsAncestor => "is_ancestor",
            Self::SymbolicRef => "symbolic_ref",
            Self::OriginHeadDefault => "origin_head_default",
            Self::ConfigTreeEntries => "config_tree_entries",
            Self::BlobBytes => "blob_bytes",
            Self::FileAtRevision => "file_at_revision",
            Self::PathExistsAt => "path_exists_at",
        }
    }
}

impl Fallback {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::Environment => "environment",
            Self::Deadline => "deadline",
            Self::Open => "open",
            Self::Untrusted => "untrusted",
            Self::Format => "format",
            Self::HistoryOverride => "history_override",
            Self::UnsupportedSpec => "unsupported_spec",
            Self::NotFound => "not_found",
            Self::RootFileShadow => "root_file_shadow",
            Self::Unresolved => "unresolved",
            Self::ObjectMissing => "object_missing",
            Self::NotACommit => "not_a_commit",
            Self::ConcurrentRefUpdate => "concurrent_ref_update",
            Self::Gix => "gix",
            Self::Panic => "panic",
            Self::BrokenRef => "broken_ref",
            Self::TagTypeMismatch => "tag_type_mismatch",
            Self::UnsupportedPath => "unsupported_path",
            Self::NonAsciiPath => "non_ascii_path",
            Self::PathThroughNonTree => "path_through_non_tree",
            Self::NotARegularFile => "not_a_regular_file",
            Self::MalformedTree => "malformed_tree",
            Self::NotABlob => "not_a_blob",
            Self::TooLarge => "too_large",
            Self::UnexpectedTarget => "unexpected_target",
        }
    }
}
