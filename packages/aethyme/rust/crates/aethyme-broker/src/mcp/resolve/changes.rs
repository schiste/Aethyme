use super::*;

/// What differs between a remembered identity and the current one.
pub fn identity_changes(
    previous: &ExecutableIdentity,
    current: &ExecutableIdentity,
) -> Vec<&'static str> {
    let mut changes = Vec::new();
    if previous.file.path != current.file.path {
        changes.push("path");
    }
    if previous.file.size != current.file.size
        || previous.file.mtime_s != current.file.mtime_s
        || previous.file.mtime_nsec != current.file.mtime_nsec
    {
        changes.push("content");
    }
    if previous.shebang != current.shebang {
        changes.push("shebang");
    }
    if previous.interpreter != current.interpreter {
        changes.push("interpreter");
    }
    changes
}
