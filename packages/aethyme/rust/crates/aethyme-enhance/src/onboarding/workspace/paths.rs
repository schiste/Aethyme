//! Repository-relative path arithmetic.

use super::*;

/// Cargo exclusions compare literal path components, retaining parent components.
pub(in crate::onboarding) fn normalized_path_components(path: &str) -> Vec<String> {
    Path::new(path)
        .components()
        .filter_map(|component| match component {
            Component::Prefix(prefix) => Some(prefix.as_os_str().to_string_lossy().into_owned()),
            Component::RootDir => Some(std::path::MAIN_SEPARATOR.to_string()),
            Component::CurDir => None,
            Component::ParentDir => Some("..".to_string()),
            Component::Normal(component) => Some(component.to_string_lossy().into_owned()),
        })
        .collect()
}

pub(in crate::onboarding) fn workspace_relative_member<'a>(
    workspace_root: &str,
    member_root: &'a str,
) -> Option<&'a str> {
    if workspace_root.is_empty() || workspace_root == "." {
        Some(member_root)
    } else if member_root == workspace_root {
        Some("")
    } else {
        member_root
            .strip_prefix(workspace_root)
            .and_then(|relative| relative.strip_prefix('/'))
    }
}

pub(in crate::onboarding) fn parent_path(path: &str) -> String {
    path.rsplit_once('/')
        .map(|(parent, _)| parent.to_string())
        .unwrap_or_else(|| ".".into())
}

pub(in crate::onboarding) fn join_repo_path(root: &str, child: &str) -> String {
    if root == "." {
        child.trim_start_matches("./").to_string()
    } else {
        format!("{root}/{}", child.trim_start_matches("./"))
    }
}
