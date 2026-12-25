//! `--name-status` output.

use super::*;

pub(in super::super) fn changed_path_log_args() -> Vec<&'static str> {
    vec![
        "log",
        "--no-walk=unsorted",
        "--stdin",
        "--name-only",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--ignore-submodules=none",
        "--no-renames",
        "--diff-merges=first-parent",
        // NUL cannot occur in a path line, so it delimits commits exactly.
        "--format=%x00%H",
    ]
}

/// `(status, path)` per `--name-status` line.
pub(in super::super) fn parse_name_status(out: &str) -> Vec<(String, String)> {
    out.lines()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            let status = parts.next()?.trim().to_string();
            let path = parts.next()?.trim().to_string();
            (!status.is_empty() && !path.is_empty()).then_some((status, path))
        })
        .collect()
}
