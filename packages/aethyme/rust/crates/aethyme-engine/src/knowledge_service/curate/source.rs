use super::*;
use std::process::Command;

fn git(root: &Path, args: &[&str]) -> Outcome<Vec<u8>> {
    let output = Command::new("git")
        .current_dir(root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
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

pub(super) fn excerpt(root: &Path, revision: &str, d: &Document) -> Outcome<String> {
    if d.path.len() > 400
        || !d.path.ends_with(".md")
        || d.path.contains(['\\', ':'])
        || d.path.chars().any(char::is_control)
        || d.path
            .split('/')
            .any(|p| p.is_empty() || p.starts_with('.'))
        || d.first == 0
        || d.last < d.first
        || d.last - d.first >= 80
    {
        return Err("invalid");
    }
    let record = git(root, &["ls-tree", "-zl", revision, "--", &d.path])?;
    let record = std::str::from_utf8(&record).map_err(|_| "invalid")?;
    let (header, path) = record.split_once('\t').ok_or("invalid")?;
    let fields = header.split_whitespace().collect::<Vec<_>>();
    let [mode, "blob", oid, len] = fields.as_slice() else {
        return Err("invalid");
    };
    if !matches!(*mode, "100644" | "100755")
        || path.strip_suffix('\0') != Some(&d.path)
        || len.parse::<usize>().unwrap_or(usize::MAX) > 262144
    {
        return Err("invalid");
    }
    let bytes = git(root, &["cat-file", "blob", oid])?;
    let text = std::str::from_utf8(&bytes).map_err(|_| "invalid")?;
    let lines = text
        .lines()
        .skip((d.first - 1) as usize)
        .take((d.last - d.first + 1) as usize)
        .collect::<Vec<_>>();
    let body = lines.join("\n");
    if lines.len() != (d.last - d.first + 1) as usize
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
