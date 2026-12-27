//! Rerun inputs for the current ref.

use super::*;

pub(super) fn add_file_watch(
    path: &Path,
    allow_missing: bool,
    watches: &mut BTreeSet<PathBuf>,
) -> Option<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_file() => {
            watches.insert(path.to_path_buf());
            Some(())
        }
        Err(error) if allow_missing && error.kind() == std::io::ErrorKind::NotFound => {
            watches.insert(path.to_path_buf());
            Some(())
        }
        _ => None,
    }
}

fn add_ref_directory_watch(
    common_dir: &Path,
    desired_parent: &Path,
    watches: &mut BTreeSet<PathBuf>,
) -> Option<()> {
    let relative = desired_parent.strip_prefix(common_dir).ok()?;
    let mut cursor = common_dir.to_path_buf();
    let mut nearest = common_dir.to_path_buf();
    for component in relative.components() {
        let Component::Normal(component) = component else {
            return None;
        };
        cursor.push(component);
        match fs::symlink_metadata(&cursor) {
            Ok(metadata) if metadata.file_type().is_dir() => nearest = cursor.clone(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            _ => return None,
        }
    }
    if nearest == common_dir {
        return None;
    }
    watches.insert(nearest);
    Some(())
}

fn valid_ref_name(name: &str) -> bool {
    name.starts_with("refs/")
        && !name.contains('\\')
        && !name.bytes().any(|byte| byte < 0x20 || byte == 0x7f)
        && name
            .split('/')
            .all(|component| !component.is_empty() && component != "." && component != "..")
        && !Path::new(name).is_absolute()
        && Path::new(name)
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

pub(super) fn add_current_ref_watch(
    manifest_dir: &Path,
    git_dir: &Path,
    common_dir: &Path,
    commit: &str,
    watches: &mut BTreeSet<PathBuf>,
) -> Option<()> {
    let ref_format = git_output(manifest_dir, &["rev-parse", "--show-ref-format"])?;
    match ref_format.as_str() {
        "reftable" => {
            let reftable = common_dir.join("reftable");
            let metadata = fs::symlink_metadata(&reftable).ok()?;
            if !metadata.file_type().is_dir() {
                return None;
            }
            watches.insert(reftable);
            return Some(());
        }
        "files" => {}
        _ => return None,
    }

    let head_ref = git_output(manifest_dir, &["symbolic-ref", "--quiet", "HEAD"]);
    let head_path = git_dir.join("HEAD");
    let worktree_head = fs::read_to_string(&head_path).ok()?;
    let worktree_head = worktree_head.trim_end_matches(['\r', '\n']);
    let Some(head_ref) = head_ref else {
        return (worktree_head == commit).then_some(());
    };
    if !valid_ref_name(&head_ref) || worktree_head != format!("ref: {head_ref}") {
        return None;
    }
    let resolved = git_output(
        manifest_dir,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{head_ref}^{{commit}}"),
        ],
    )?;
    if resolved != commit {
        return None;
    }

    let loose_ref = common_dir.join(&head_ref);
    let parent = loose_ref.parent()?;
    let packed_refs = common_dir.join("packed-refs");
    match fs::symlink_metadata(&loose_ref) {
        Ok(metadata) if metadata.file_type().is_file() => {
            watches.insert(loose_ref);
            Some(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            add_file_watch(&packed_refs, false, watches)?;
            add_ref_directory_watch(common_dir, parent, watches)
        }
        _ => None,
    }
}
