//! Writing a map into the graph store.

pub(super) fn read_option(args: &[String], flag: &str) -> Result<String, String> {
    args.windows(2)
        .find(|pair| pair[0] == flag)
        .map(|pair| pair[1].clone())
        .ok_or_else(|| format!("missing required option: {flag}"))
}

pub(super) fn read_options(args: &[String], flag: &str) -> Vec<String> {
    args.windows(2)
        .filter(|pair| pair[0] == flag)
        .map(|pair| pair[1].clone())
        .collect()
}

pub(super) fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|arg| arg == flag)
}

/// Resolve a structured node id like `file:Repo:src/lib.rs` to its repo-relative
/// path. Returns `None` for non-file kinds (areas, symbols, unresolved imports).
pub(super) fn file_path_from_id(id: &str) -> Option<String> {
    let rest = id.strip_prefix("file:")?;
    let after_repo = rest.split_once(':')?.1;
    Some(after_repo.to_string())
}
