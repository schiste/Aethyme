//! The disposable repository a plan is generated in.

use super::*;

pub(super) struct ProposedRepository {
    pub(super) _temporary: tempfile::TempDir,
    pub(super) root: PathBuf,
}

impl ProposedRepository {
    pub(super) fn from_committed_head(repo: &Path, head: &str) -> Result<Self, String> {
        let temporary = tempfile::Builder::new()
            .prefix("aethyme-upgrade-proposal-")
            .tempdir()
            .map_err(|error| format!("create disposable upgrade directory: {error}"))?;
        let root = temporary.path().join("repository");
        // A plan needs the pinned tree, not the source's history or unrelated
        // refs. Fetch that commit through pack transport: copying loose objects
        // (clone --local/--shared) can race source repacking or later pruning.
        let object_format = match head.len() {
            40 => "sha1",
            64 => "sha256",
            _ => return Err("unsupported repository commit hash format".into()),
        };
        let initialized = Command::new("git")
            .args(["init", "--quiet"])
            // Older SHA-1-only Git ignores this variable; newer Git honors it
            // over the user's default, including for SHA-256 repositories.
            .env("GIT_DEFAULT_HASH", object_format)
            .arg(&root)
            .output()
            .map_err(|error| format!("initialize committed repository: {error}"))?;
        if !initialized.status.success() {
            return Err(format!(
                "initialize committed repository: {}",
                String::from_utf8_lossy(&initialized.stderr).trim()
            ));
        }
        let fetched = Command::new("git")
            .current_dir(&root)
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "fetch",
                "--quiet",
                "--depth=1",
                "--no-tags",
                "--no-write-commit-graph",
                "--no-recurse-submodules",
                "--",
            ])
            .arg(repo)
            .arg(head)
            .output()
            .map_err(|error| format!("materialize committed repository: {error}"))?;
        if !fetched.status.success() {
            return Err(format!(
                "materialize committed repository: {}",
                String::from_utf8_lossy(&fetched.stderr).trim()
            ));
        }
        git(
            &root,
            &[
                "-c",
                "core.hooksPath=/dev/null",
                "checkout",
                "--quiet",
                "--detach",
                head,
            ],
        )?;

        // Preserve the same origin as the former clone-based snapshot: use
        // the source's configured origin, or its checkout path if absent.
        let origin = git(repo, &["remote", "get-url", "origin"])
            .ok()
            .filter(|origin| !origin.is_empty())
            .unwrap_or_else(|| repo.to_string_lossy().into_owned());
        git(&root, &["remote", "add", "origin", &origin])?;
        Ok(Self {
            _temporary: temporary,
            root,
        })
    }

    pub(super) fn root(&self) -> &Path {
        &self.root
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TreeEntry {
    pub(super) sha256: String,
    pub(super) file_mode: String,
}
