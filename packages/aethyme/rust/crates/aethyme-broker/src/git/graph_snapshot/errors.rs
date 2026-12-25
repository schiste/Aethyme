//! Snapshot errors and the object format.

use super::*;

pub(in super::super) fn graph_snapshot_error(message: &str) -> GitError {
    GitError::Spawn {
        args: "isolate exact graph source".into(),
        source: std::io::Error::new(std::io::ErrorKind::InvalidData, message),
    }
}

pub(in super::super) fn graph_snapshot_object_format(
    commit: &str,
) -> Result<&'static str, GitError> {
    match commit.len() {
        40 if commit.bytes().all(|byte| byte.is_ascii_hexdigit()) => Ok("sha1"),
        64 if commit.bytes().all(|byte| byte.is_ascii_hexdigit()) => Ok("sha256"),
        _ => Err(graph_snapshot_error(
            "graph snapshot requires an exact commit object ID",
        )),
    }
}
