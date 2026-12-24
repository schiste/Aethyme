//! Requests to the object reader and their verification.

use super::*;

impl GitHasher {
    pub(super) fn hex(self) -> String {
        match self {
            Self::Sha1(hasher) => hex(&hasher.finalize()),
            Self::Sha256(hasher) => hex(&hasher.finalize()),
        }
    }
}

impl ObjectReader {
    pub(super) fn open(repo: &Path) -> Result<Self, ArchiveError> {
        let format = match git_text(repo, &["rev-parse", "--show-object-format"])?.as_str() {
            "sha1" => ObjectFormat::Sha1,
            "sha256" => ObjectFormat::Sha256,
            other => {
                return Err(ArchiveError::Git {
                    detail: format!("unsupported object format {other:?}"),
                });
            }
        };
        let mut child = git(repo)
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| ArchiveError::Git {
                detail: format!("could not start git cat-file: {error}"),
            })?;
        let stdin = child.stdin.take().expect("piped");
        let stdout = BufReader::new(child.stdout.take().expect("piped"));
        Ok(Self {
            child,
            stdin,
            stdout,
            format,
        })
    }

    pub(super) fn pipe_error(&self, error: std::io::Error) -> ArchiveError {
        ArchiveError::Git {
            detail: format!("git cat-file: {error}"),
        }
    }

    /// Ask for `oid`; return its type and size, or `None` when it is missing.
    pub(super) fn request(&mut self, oid: &str) -> Result<Option<(String, u64)>, ArchiveError> {
        writeln!(self.stdin, "{oid}")
            .and_then(|()| self.stdin.flush())
            .map_err(|e| self.pipe_error(e))?;
        let mut header = String::new();
        self.stdout
            .read_line(&mut header)
            .map_err(|e| self.pipe_error(e))?;
        let fields: Vec<&str> = header.trim_end().split(' ').collect();
        match fields.as_slice() {
            [found, kind, size] if *found == oid => {
                let size = size.parse().map_err(|_| ArchiveError::Git {
                    detail: format!("unreadable cat-file header {header:?}"),
                })?;
                Ok(Some((kind.to_string(), size)))
            }
            [_, "missing"] | [_, "ambiguous"] => Ok(None),
            _ => Err(ArchiveError::Git {
                detail: format!("unexpected cat-file header {header:?}"),
            }),
        }
    }
}
