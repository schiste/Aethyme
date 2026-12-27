//! Finding submodules that hold unsaved work.

use super::*;

/// Submodule name by path, from the checkout's `.gitmodules` (parsed by Git,
/// run in the superproject).
fn submodule_names(
    ctx: &Ctx<'_>,
) -> Result<std::collections::BTreeMap<String, String>, SnapshotError> {
    let mut names = std::collections::BTreeMap::new();
    if !ctx.folder.join(".gitmodules").is_file() {
        return Ok(names);
    }
    let output = ctx.call(
        &[
            "config",
            "--file",
            ".gitmodules",
            "--null",
            "--get-regexp",
            r"^submodule\..*\.path$",
        ],
        None,
        None,
        false,
        &[],
    )?;
    for record in output.stdout.split(|byte| *byte == 0) {
        let text = String::from_utf8_lossy(record);
        if let Some((key, value)) = text.split_once('\n')
            && let Some(name) = key
                .strip_prefix("submodule.")
                .and_then(|rest| rest.strip_suffix(".path"))
        {
            names.insert(value.to_string(), name.to_string());
        }
    }
    Ok(names)
}

/// The Git directory of a checked-out submodule, only when it is a real
/// directory under `<common>/modules/` that the submodule's `.git` file names.
/// Anything else is not trusted: no Git runs inside it.
fn trusted_submodule_git_dir(ctx: &Ctx<'_>, sub: &Path, name: Option<&String>) -> Option<PathBuf> {
    let name = name?;
    if !Path::new(name)
        .components()
        .all(|part| matches!(part, std::path::Component::Normal(_)))
    {
        return None;
    }
    let git_dir = ctx.common.join("modules").join(name);
    let metadata = std::fs::symlink_metadata(&git_dir).ok()?;
    if !metadata.is_dir() {
        return None;
    }
    let pointer = sub.join(".git");
    if !std::fs::symlink_metadata(&pointer).ok()?.is_file() {
        return None;
    }
    let text = std::fs::read_to_string(&pointer).ok()?;
    let target = text.trim().strip_prefix("gitdir:")?.trim();
    let target = sub.join(target);
    (target.canonicalize().ok()? == git_dir.canonicalize().ok()?).then_some(git_dir)
}

/// A submodule whose work lives only in the checkout. Judged from the
/// superproject (`--git-dir` under `<common>/modules/`, `--work-tree` the
/// submodule folder); Git never runs with a nested repository's own `.git`.
pub(super) fn unsaved_submodules(
    ctx: &Ctx<'_>,
    stage_listing: &[u8],
) -> Result<Vec<String>, SnapshotError> {
    let mut unsaved = Vec::new();
    let mut names = None;
    for entry in stage_listing
        .split(|byte| *byte == 0)
        .filter(|e| !e.is_empty())
    {
        // `<mode> <oid> <stage>\t<path>`
        let Some(tab) = entry.iter().position(|byte| *byte == b'\t') else {
            continue;
        };
        let meta = String::from_utf8_lossy(&entry[..tab]).into_owned();
        let mut fields = meta.split_whitespace();
        let (Some("160000"), Some(recorded)) = (fields.next(), fields.next()) else {
            continue;
        };
        let relative = path_from_bytes(&entry[tab + 1..]);
        let sub = ctx.folder.join(&relative);
        if std::fs::symlink_metadata(sub.join(".git")).is_err() {
            // Not checked out: nothing of it lives here.
            continue;
        }
        if names.is_none() {
            names = Some(submodule_names(ctx)?);
        }
        let name = names
            .as_ref()
            .and_then(|names| names.get(&relative.display().to_string()));
        let Some(git_dir) = trusted_submodule_git_dir(ctx, &sub, name) else {
            unsaved.push(relative.display().to_string());
            continue;
        };
        let (git_dir_arg, work_tree_arg) = (
            git_dir.to_string_lossy().into_owned(),
            sub.to_string_lossy().into_owned(),
        );
        let call = |args: &[&str]| {
            let mut full = vec![
                "--git-dir",
                git_dir_arg.as_str(),
                "--work-tree",
                work_tree_arg.as_str(),
            ];
            full.extend_from_slice(args);
            ctx.call(&full, None, None, true, &[])
        };
        let status = call(&["status", "--porcelain"])?;
        if !status.status.success() || !status.stdout.is_empty() {
            unsaved.push(relative.display().to_string());
            continue;
        }
        let head = call(&["rev-parse", "--verify", "HEAD"])?;
        let head = String::from_utf8_lossy(&head.stdout).trim().to_string();
        if head == recorded {
            // A gitlink at its checked-out commit holds nothing more.
            continue;
        }
        let remotes = call(&["branch", "-r", "--contains", &head])?;
        if !remotes.status.success() || remotes.stdout.iter().all(u8::is_ascii_whitespace) {
            unsaved.push(relative.display().to_string());
        }
    }
    Ok(unsaved)
}
