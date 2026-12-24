//! Which environment and paths a cached build may use.

use crate::environments::compile::CompiledComponent;
use crate::environments::spec::Runtime;
use std::collections::BTreeMap;
use std::path::{Component, Path};

pub(super) fn valid_cache_env(env: &BTreeMap<String, String>, pass_env: &[String]) -> bool {
    let valid_name = |name: &str| {
        let mut bytes = name.bytes();
        matches!(bytes.next(), Some(b'A'..=b'Z' | b'a'..=b'z' | b'_'))
            && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    };
    env.iter()
        .all(|(name, value)| valid_name(name) && !value.contains('\0'))
        && pass_env.iter().all(|name| valid_name(name))
}

/// Whether `path` names a subdirectory of the worktree: relative, non-empty,
/// only normal components. `.`, `..` or an absolute path would make a cache
/// hit replace the worktree itself, or something outside it.
pub fn is_worktree_subdirectory(path: &str) -> bool {
    let path = Path::new(path);
    path.components().next().is_some()
        && path.components().all(|c| matches!(c, Component::Normal(_)))
}

/// The directory a cacheable build writes, relative to the worktree.
pub fn output_of(component: &CompiledComponent) -> Option<&str> {
    component
        .build_output
        .as_deref()
        .or(match component.runtime {
            Runtime::Static => component.serve_dir.as_deref(),
            _ => None,
        })
}
