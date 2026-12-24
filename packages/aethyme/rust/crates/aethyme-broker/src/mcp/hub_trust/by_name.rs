use super::*;

// ── the request ────────────────────────────────────────────────────────────

/// What a client may say on the by-name path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ByName {
    pub name: String,
    /// The checkout the client works in (repository entries and the server's
    /// working directory when the entry has none).
    pub repo_root: Option<PathBuf>,
    /// The scope the client expects the entry to have.
    pub scope: Option<Scope>,
    pub from_worktree: bool,
}

impl ByName {
    /// Parse an `attach_by_name` hello. Anything that would be a command is
    /// refused rather than ignored, so a confused or hostile client is told.
    pub fn from_hello(hello: &Value) -> Result<Self, &'static str> {
        if FORBIDDEN_FIELDS
            .iter()
            .any(|field| hello.get(field).is_some())
        {
            return Err("client_commands_refused");
        }
        let name = hello
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| {
                !name.is_empty() && name.len() <= 128 && name.chars().all(|c| !c.is_control())
            })
            .ok_or("invalid_attach")?
            .to_string();
        let repo_root = match hello.get("repo_root") {
            None | Some(Value::Null) => None,
            Some(value) => {
                let path = Path::new(value.as_str().ok_or("invalid_attach")?);
                if !path.is_absolute() || path.as_os_str().len() > 4096 {
                    return Err("invalid_attach");
                }
                Some(path.to_path_buf())
            }
        };
        let scope = match hello.get("scope").and_then(Value::as_str) {
            None => None,
            Some("host") => Some(Scope::Host),
            Some("repository") => Some(Scope::Repository),
            Some(_) => return Err("invalid_attach"),
        };
        let from_worktree = match hello.get("from_worktree") {
            None => false,
            Some(value) => value.as_bool().ok_or("invalid_attach")?,
        };
        Ok(Self {
            name,
            repo_root,
            scope,
            from_worktree,
        })
    }
}
