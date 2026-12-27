use super::*;

impl ByNameRoute {
    pub(super) fn hello(&self) -> Value {
        let mut hello = json!({
            "hub": 1,
            "op": "attach_by_name",
            "build": build_identity(),
            "name": self.name,
            "scope": match self.scope {
                Scope::Host => "host",
                Scope::Repository => "repository",
            },
            "from_worktree": self.from_worktree,
        });
        if let Some(root) = &self.repo_root {
            hello["repo_root"] = json!(root);
        }
        hello
    }
}

/// `<host state>/mcp/hub`, canonical.
pub fn hub_directory() -> Option<PathBuf> {
    let directory = super::super::host_directory()?.join("hub");
    create_private_directory(&directory).ok()?;
    directory.canonicalize().ok()
}

pub(super) fn create_private_directory(directory: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)?;
    std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))
}

pub(super) fn remaining(deadline: Instant) -> Duration {
    deadline
        .saturating_duration_since(Instant::now())
        .max(Duration::from_millis(1))
}
