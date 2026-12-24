//! The long-lived Git object reader.

use super::*;

/// Refuse a partial clone: objects it omitted would otherwise surface as
/// missing part-way through, or be fetched from a promisor remote.
pub(crate) fn refuse_partial_clone(repo: &Path) -> Result<(), ArchiveError> {
    let output = git_output(
        repo,
        &[
            "config",
            "--get-regexp",
            r"^(extensions\.partialclone|remote\..*\.promisor|remote\..*\.partialclonefilter)$",
        ],
    )?;
    match output.status.code() {
        Some(0) => Err(ArchiveError::PartialClone {
            setting: String::from_utf8_lossy(&output.stdout)
                .lines()
                .next()
                .unwrap_or_default()
                .to_string(),
        }),
        // 1: no such key.
        Some(1) => Ok(()),
        _ => Err(ArchiveError::Git {
            detail: format!(
                "git config: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        }),
    }
}

/// `git cat-file --batch`, one object at a time.
pub(super) struct ObjectReader {
    pub(super) child: Child,
    pub(super) stdin: ChildStdin,
    pub(super) stdout: BufReader<ChildStdout>,
    pub(super) format: ObjectFormat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ObjectFormat {
    Sha1,
    Sha256,
}

impl ObjectFormat {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Sha1 => "sha1",
            Self::Sha256 => "sha256",
        }
    }
}

/// Hash content as a Git object of `kind`, in `format`.
pub(super) enum GitHasher {
    Sha1(sha1::Sha1),
    Sha256(Sha256),
}

impl GitHasher {
    pub(super) fn new(format: ObjectFormat, kind: &str, size: u64) -> Self {
        let header = format!("{kind} {size}\0");
        match format {
            ObjectFormat::Sha1 => {
                let mut hasher = <sha1::Sha1 as Digest>::new();
                hasher.update(header.as_bytes());
                Self::Sha1(hasher)
            }
            ObjectFormat::Sha256 => {
                let mut hasher = Sha256::new();
                hasher.update(header.as_bytes());
                Self::Sha256(hasher)
            }
        }
    }

    pub(super) fn update(&mut self, bytes: &[u8]) {
        match self {
            Self::Sha1(hasher) => Digest::update(hasher, bytes),
            Self::Sha256(hasher) => hasher.update(bytes),
        }
    }
}
