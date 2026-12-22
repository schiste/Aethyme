use super::*;
use std::process::Command;

pub(in crate::knowledge_service) fn git(root: &Path, args: &[&str]) -> Outcome<Vec<u8>> {
    let output = Command::new("git")
        .current_dir(root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_WORK_TREE")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .arg("--literal-pathspecs")
        .args(args)
        .output()
        .map_err(|_| "unavailable")?;
    if !output.status.success() {
        return Err("unavailable");
    }
    Ok(output.stdout)
}

pub(super) fn head(root: &Path) -> Outcome<String> {
    let hash = String::from_utf8(git(root, &["rev-parse", "--verify", "HEAD^{commit}"])?)
        .map_err(|_| "unavailable")?;
    Ok(hash.trim().to_owned())
}

pub(super) fn excerpt(
    root: &Path,
    revision: &str,
    d: &Document,
    cache: &mut BTreeMap<String, Vec<u8>>,
) -> Outcome<String> {
    range(root, revision, &d.path, d.first, d.last, cache)
}

pub(super) fn range(
    root: &Path,
    revision: &str,
    path: &str,
    first: u32,
    last: u32,
    cache: &mut BTreeMap<String, Vec<u8>>,
) -> Outcome<String> {
    if path.len() > 400
        || !path.ends_with(".md")
        || path.contains(['\\', ':'])
        || path.chars().any(char::is_control)
        || path.split('/').any(|p| p.is_empty() || p.starts_with('.'))
        || first == 0
        || last < first
        || last - first >= 80
    {
        return Err("invalid");
    }
    if !cache.contains_key(path) {
        cache.insert(path.to_string(), super::blob::load(root, revision, path)?);
    }
    let bytes = &cache[path];
    let text = std::str::from_utf8(bytes).map_err(|_| "invalid")?;
    let lines = text
        .lines()
        .skip((first - 1) as usize)
        .take((last - first + 1) as usize)
        .collect::<Vec<_>>();
    let body = lines.join("\n");
    if lines.len() != (last - first + 1) as usize
        || body.len() > 4096
        || body.trim().is_empty()
        || body
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
    {
        return Err("invalid");
    }
    Ok(body)
}
