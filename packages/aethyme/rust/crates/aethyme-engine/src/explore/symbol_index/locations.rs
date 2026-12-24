//! Refreshing the last-use time of a cache file.

use super::*;

/// Default host cache location for this repository's index, or `None` when
/// the repository is ephemeral (under the system temp directory) and no cache
/// directory was named explicitly: throwaway checkouts should not accumulate
/// host state.
pub(in crate::explore) fn default_location(root: &Path) -> Option<PathBuf> {
    let explicit = std::env::var_os("AETHYME_HOST_CACHE_DIR").filter(|path| !path.is_empty());
    if explicit.is_none() {
        let temp = std::env::temp_dir();
        let temp = temp.canonicalize().unwrap_or(temp);
        if root.starts_with(&temp) {
            return None;
        }
    }
    let base = explicit
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("XDG_CACHE_HOME")
                .filter(|path| !path.is_empty())
                .map(|path| PathBuf::from(path).join("aethyme"))
        })
        .or_else(|| {
            let home = PathBuf::from(std::env::var_os("HOME")?);
            Some(if cfg!(target_os = "macos") {
                home.join("Library/Caches/Aethyme")
            } else {
                home.join(".cache/aethyme")
            })
        })?;
    Some(location_under(&base, root))
}

pub(in crate::explore) fn location_under(base: &Path, root: &Path) -> PathBuf {
    let digest = format!("{:x}", Sha256::digest(root.to_string_lossy().as_bytes()));
    base.join("symbol-index")
        .join(format!("v{CACHE_SCHEMA_VERSION}"))
        .join(format!("{}.bin", &digest[..32]))
}

#[cfg(all(test, unix))]
mod location_tests {
    use super::*;

    const CHILD: &str = "AETHYME_TEST_CACHE_CASE";

    /// The cache directory comes from the environment, so each case runs in a
    /// child process with its own.
    #[test]
    fn the_cache_directory_follows_the_environment() {
        if let Ok(expected) = std::env::var(CHILD) {
            let found = default_location(Path::new("/srv/repo"));
            let base = found.as_ref().map(|path| {
                let base = path.ancestors().nth(3).unwrap();
                base.display().to_string()
            });
            assert_eq!(base.unwrap_or_default(), expected);
            return;
        }
        let home = if cfg!(target_os = "macos") {
            "/h/Library/Caches/Aethyme"
        } else {
            "/h/.cache/aethyme"
        };
        for (host, xdg, expected) in [
            (Some("/explicit"), Some("/x"), "/explicit"),
            (None, Some("/x"), "/x/aethyme"),
            (Some(""), Some(""), home),
        ] {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            child
                .args([
                    "--exact",
                    "explore::symbol_index::locations::location_tests::\
                     the_cache_directory_follows_the_environment",
                ])
                .env(CHILD, expected)
                .env("HOME", "/h")
                .env_remove("AETHYME_HOST_CACHE_DIR")
                .env_remove("XDG_CACHE_HOME");
            if let Some(value) = host {
                child.env("AETHYME_HOST_CACHE_DIR", value);
            }
            if let Some(value) = xdg {
                child.env("XDG_CACHE_HOME", value);
            }
            let output = child.output().unwrap();
            let said = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && said.contains("1 passed"),
                "{said}"
            );
        }
    }
}

pub(super) fn definition_of(node: &Node) -> Option<Definition> {
    let kind = match node {
        Node::Function(_) => "function",
        Node::Method(_) => "method",
        Node::Class(_) => "class",
        Node::Struct(_) => "struct",
        Node::Enum(_) => "enum",
        Node::Interface(_) => "interface",
        Node::Trait(_) => "trait",
        Node::TypeAlias(_) => "type",
        Node::GlobalVariable(_) => "variable",
        _ => return None,
    };
    let name = node.name()?;
    let range = node.source_range()?;
    Some(Definition {
        name: name.rsplit(['.', ':']).next().unwrap_or(name).to_string(),
        kind: kind.into(),
        start_line: range.start_line(),
        end_line: range.end_line(),
    })
}
