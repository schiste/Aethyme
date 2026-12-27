//! State errors and their stable codes.

use super::*;

#[derive(Debug, thiserror::Error)]
pub enum CollaborationStateError {
    #[error(
        "no host state directory is available because HOME is unset; set AETHYME_HOST_STATE_DIR"
    )]
    Unavailable,
    #[error(
        "repository {} is under the system temporary directory, so the implicit host state \
         directory is withheld; set AETHYME_HOST_STATE_DIR explicitly",
        repository.display()
    )]
    EphemeralRepository { repository: PathBuf },
    #[error("collaboration root {} must be an absolute path", root.display())]
    RelativeRoot { root: PathBuf },
    #[error(
        "collaboration root {} {} the {} {}, which legacy cleanup can reach; {}",
        root.display(),
        overlap.describe(),
        kind.describe(),
        forbidden.display(),
        kind.remedy()
    )]
    Overlap {
        root: PathBuf,
        forbidden: PathBuf,
        kind: ForbiddenKind,
        overlap: Overlap,
    },
    #[error(
        "collaboration root {} is inside the Git working tree {}, where a clean or checkout \
         can remove it; point AETHYME_HOST_STATE_DIR (or XDG_STATE_HOME) outside it",
        root.display(),
        worktree.display()
    )]
    InsideGitWorktree { root: PathBuf, worktree: PathBuf },
    #[error(
        "{} must be owned by this user with no group or other access (found mode {:o}, owner \
         uid {}); fix it by hand with chmod 700, or remove it if it is not Aethyme's",
        path.display(),
        mode,
        owner
    )]
    InsecurePermissions {
        path: PathBuf,
        mode: u32,
        owner: u32,
    },
    #[error(
        "{} already holds files but has no {ROOT_MARKER}, so it is not a collaboration root; \
         move them away or choose another host state directory",
        root.display()
    )]
    ForeignRoot { root: PathBuf },
    #[error(
        "project key {key:?} is invalid: use 1-64 lowercase ASCII letters, digits and '-', \
         not starting with '-'"
    )]
    InvalidProjectKey { key: String },
    #[error(
        "{} has schema {found}, readable only by binaries supporting schema {min_compatible} or \
         later; this binary supports {COLLABORATION_STATE_SCHEMA_VERSION}. Upgrade Aethyme",
        path.display()
    )]
    SchemaTooNew {
        path: PathBuf,
        found: i64,
        min_compatible: i64,
    },
    #[error(
        "{} belongs to project {found:?}, not {expected:?}; a project directory is never \
         renamed or copied into place",
        path.display()
    )]
    ProjectMismatch {
        path: PathBuf,
        expected: String,
        found: String,
    },
    #[error("{} is not a collaboration state database", path.display())]
    NotACollaborationDatabase { path: PathBuf },
    #[error("{}", crate::host_state::describe_host_state_io(path, source))]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{}: {}", path.display(), crate::host_state::describe_host_state_sqlite(source))]
    Sqlite {
        path: PathBuf,
        source: rusqlite::Error,
    },
}

impl CollaborationStateError {
    /// A stable machine-readable code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unavailable => "unavailable",
            Self::EphemeralRepository { .. } => "ephemeral_repository",
            Self::RelativeRoot { .. } => "relative_root",
            Self::Overlap { .. } => "overlaps_cleanup_root",
            Self::InsideGitWorktree { .. } => "inside_git_worktree",
            Self::InsecurePermissions { .. } => "insecure_permissions",
            Self::ForeignRoot { .. } => "foreign_root",
            Self::InvalidProjectKey { .. } => "invalid_project_key",
            Self::SchemaTooNew { .. } => "schema_too_new",
            Self::ProjectMismatch { .. } => "project_mismatch",
            Self::NotACollaborationDatabase { .. } => "not_a_collaboration_database",
            Self::Io { .. } => "io",
            Self::Sqlite { .. } => "sqlite",
        }
    }
}

pub(super) fn io(path: &Path, source: std::io::Error) -> CollaborationStateError {
    CollaborationStateError::Io {
        path: path.to_path_buf(),
        source,
    }
}

pub(super) fn sqlite(path: &Path, source: rusqlite::Error) -> CollaborationStateError {
    CollaborationStateError::Sqlite {
        path: path.to_path_buf(),
        source,
    }
}
