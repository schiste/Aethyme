//! Which environment variables Git reads.

use super::*;

pub(in super::super) fn is_git_environment_key(key: &std::ffi::OsStr) -> bool {
    key.to_string_lossy()
        .to_ascii_uppercase()
        .starts_with("GIT_")
}

pub(in super::super) fn unsafe_graph_git_environment_key(key: &std::ffi::OsStr) -> bool {
    matches!(
        key.to_string_lossy().to_ascii_uppercase().as_str(),
        "GIT_DIR"
            | "GIT_WORK_TREE"
            | "GIT_COMMON_DIR"
            | "GIT_INDEX_FILE"
            | "GIT_OBJECT_DIRECTORY"
            | "GIT_OBJECT_DIRECTORY_RELATIVE"
            | "GIT_ALTERNATE_OBJECT_DIRECTORIES"
            | "GIT_NAMESPACE"
            | "GIT_REPLACE_REF_BASE"
            | "GIT_GRAFT_FILE"
            | "GIT_SHALLOW_FILE"
            | "GIT_CEILING_DIRECTORIES"
            | "GIT_DISCOVERY_ACROSS_FILESYSTEM"
            | "GIT_PREFIX"
    )
}

pub(in super::super) fn unsafe_session_commit_git_environment_key(key: &std::ffi::OsStr) -> bool {
    let normalized = key.to_string_lossy().to_ascii_uppercase();
    unsafe_graph_git_environment_key(std::ffi::OsStr::new(&normalized))
        || normalized == "GIT_EXEC_PATH"
        || normalized == "GIT_CONFIG"
        || normalized.starts_with("GIT_CONFIG_")
}
