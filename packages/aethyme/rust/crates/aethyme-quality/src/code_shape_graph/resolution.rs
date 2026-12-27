//! Resolving import specifiers to analyzed files.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

pub(super) fn normalize(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::Normal(s) => out.push(s),
            Component::CurDir => (),
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            _ => return None,
        }
    }
    Some(out)
}

pub(super) fn resolve(base: &Path, known: &BTreeSet<PathBuf>) -> Option<PathBuf> {
    let base = normalize(base)?;
    let mut candidates = vec![base.clone()];
    if matches!(
        base.extension().and_then(|s| s.to_str()),
        Some("js" | "jsx" | "mjs" | "cjs")
    ) {
        for ext in ["ts", "tsx"] {
            candidates.push(base.with_extension(ext));
        }
    }
    for ext in ["ts", "tsx", "js", "jsx", "mjs", "cjs", "py"] {
        let mut p = base.as_os_str().to_os_string();
        p.push(format!(".{ext}"));
        candidates.push(PathBuf::from(p));
        candidates.push(base.join(format!("index.{ext}")));
    }
    candidates.push(base.join("__init__.py"));
    candidates.into_iter().find(|p| known.contains(p))
}
