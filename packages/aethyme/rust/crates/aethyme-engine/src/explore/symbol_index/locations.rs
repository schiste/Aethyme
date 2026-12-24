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
