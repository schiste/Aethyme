//! Proving a partial copy is held elsewhere.

use super::*;

/// Every commit the record names is one the plan archives, or in its history:
/// otherwise the staging may be all that says what the checkout held.
pub(in super::super) fn prove_recorded_tips_held(
    repository: &GitRepo,
    record: &RetirementArchiveRecord,
    plan: &CleanupResolvePlan,
    deadline: Option<Instant>,
) -> Result<(), Unproven> {
    let planned = [
        Some(plan.head.as_str()),
        plan.branch_tip.as_deref(),
        plan.checkout_branch_tip.as_deref(),
    ];
    let recorded = [
        Some(record.head.as_str()),
        record.branch_tip.as_deref(),
        record.checkout_branch_tip.as_deref(),
    ];
    for tip in recorded.into_iter().flatten() {
        check_time(deadline)?;
        if planned.contains(&Some(tip)) {
            continue;
        }
        let mut command = crate::git::git_command();
        command
            .args(["cat-file", "--batch-check"])
            .current_dir(repository.root())
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_NO_LAZY_FETCH", "1");
        let output = run_recovery_git_output_with_input_limited(
            &mut command,
            format!("{tip}\n").as_bytes(),
            proof_git_deadline(deadline)?,
            "recorded staging commit inspection",
        )
        .map_err(Unproven::Operational)?;
        if output.stdout.ends_with(b" missing\n") {
            return Err(Unproven::Fact(
                "its record names a commit this repository no longer has".into(),
            ));
        }
        let _git_deadline = crate::git::limit_git_until(proof_git_deadline(deadline)?);
        let mut held = false;
        for root in planned.into_iter().flatten() {
            held = held
                || repository
                    .is_ancestor_checked(tip, root)
                    .map_err(|error| Unproven::Operational(error.to_string()))?;
        }
        if !held {
            return Err(Unproven::Fact(
                "its record names a commit outside the history the plan archives".into(),
            ));
        }
    }
    Ok(())
}

fn staging_tree(root: &Path, deadline: Option<Instant>) -> Result<StagingTree, Unproven> {
    let mut tree = StagingTree::default();
    let mut pending = vec![(PathBuf::new(), 0_usize)];
    let mut visited = 0_usize;
    while let Some((relative, depth)) = pending.pop() {
        if depth > MAX_RECOVERY_ARCHIVE_TREE_DEPTH {
            return Err(Unproven::Fact("it is nested too deep to compare".into()));
        }
        let directory = root.join(&relative);
        let unreadable = || format!("cannot read {}", directory.display());
        let entries = std::fs::read_dir(&directory).map_err(operational(unreadable()))?;
        for entry in entries {
            check_time(deadline)?;
            visited += 1;
            if visited > MAX_RECOVERY_ARCHIVE_TREE_ENTRIES {
                return Err(Unproven::Fact(
                    "it holds too many entries to compare".into(),
                ));
            }
            let entry = entry.map_err(operational(unreadable()))?;
            let kind = entry.file_type().map_err(operational(unreadable()))?;
            let path = relative.join(entry.file_name());
            if kind.is_dir() {
                tree.directories.push(path.clone());
                pending.push((path, depth + 1));
            } else if kind.is_file() || kind.is_symlink() {
                tree.files.insert(path);
            } else {
                return Err(Unproven::Fact("it holds a special file".into()));
            }
        }
    }
    Ok(tree)
}

/// The staging's tree, once each file is proven to hold nothing the checkout
/// does not hold at a path `plan` archives. A manifest, a commit bundle, or
/// anything else the checkout's files cannot be compared with is a fact
/// against it.
pub(in super::super) fn prove_partial_held_by_checkout(
    partial: &Path,
    plan: &CleanupResolvePlan,
    deadline: Option<Instant>,
) -> Result<StagingTree, Unproven> {
    let by_path = |files: &[ArchivedFile]| {
        files
            .iter()
            .map(|file| (file.path.clone(), file.symlink))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let untracked = by_path(&plan.untracked_files);
    let ignored = by_path(&plan.ignored_files);
    let worktree = Path::new(&plan.worktree_path);
    let tree = staging_tree(partial, deadline)?;
    // Every name first, so one that decides is not found after reading all
    // the content before it.
    let mut copies = Vec::new();
    for relative in &tree.files {
        let text = relative
            .to_str()
            .ok_or_else(|| Unproven::Fact("it holds a non-UTF-8 name".into()))?;
        let planned = match text.split_once('/') {
            None if text == RETIREMENT_ARCHIVE_RECORD_FILE => continue,
            None if text == STAGED_PATCH_FILE || text == UNSTAGED_PATCH_FILE => {
                copies.push((text, None));
                continue;
            }
            Some((UNTRACKED_DIRECTORY, path)) => (path, untracked.get(path)),
            Some((IGNORED_DIRECTORY, path)) => (path, ignored.get(path)),
            _ => {
                return Err(Unproven::Fact(format!(
                    "it holds {text}, which cannot be compared with the checkout"
                )));
            }
        };
        let (path, Some(symlink)) = planned else {
            return Err(Unproven::Fact(format!(
                "it holds {text}, which the current plan does not archive"
            )));
        };
        copies.push((text, Some((path, *symlink))));
    }
    for (text, planned) in copies {
        check_time(deadline)?;
        let copy = partial.join(text);
        match planned {
            None => {
                let (bytes, sha256) = if text == STAGED_PATCH_FILE {
                    (plan.staged_patch_bytes, &plan.staged_patch_sha256)
                } else {
                    (plan.unstaged_patch_bytes, &plan.unstaged_patch_sha256)
                };
                let held = describe_untracked_until(&copy, text, deadline)
                    .map_err(operational(format!("cannot read its {text}")))?;
                if !held.is_some_and(|held| {
                    !held.symlink && held.bytes == bytes && held.sha256 == *sha256
                }) {
                    return Err(Unproven::Fact(format!(
                        "its {text} is not the checkout's current one"
                    )));
                }
            }
            Some((path, symlink)) => {
                prove_copy_held(&copy, text, worktree, path, symlink, deadline)?;
            }
        }
    }
    Ok(tree)
}

/// Whether the checkout's file at `path` starts with everything `copy` holds
/// (a copy cut short is a prefix of its source; a source that only grew still
/// starts with it). A link must be the same link. Follows no link.
fn prove_copy_held(
    copy: &Path,
    name: &str,
    worktree: &Path,
    path: &str,
    symlink: bool,
    deadline: Option<Instant>,
) -> Result<(), Unproven> {
    let fact = |reason: &str| Unproven::Fact(format!("its {name} {reason}"));
    if !is_contained_relative(path) {
        return Err(fact("is not a contained path"));
    }
    let in_checkout = |path: &Path| match std::fs::symlink_metadata(path) {
        Ok(metadata) => Ok(metadata.file_type()),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            Err(fact("is no longer in the checkout"))
        }
        Err(error) => Err(operational(format!("cannot inspect {name}"))(error)),
    };
    // A parent that became a link would compare with a file outside the
    // checkout.
    let mut parent = worktree.to_path_buf();
    for component in Path::new(path).components() {
        if !in_checkout(&parent)?.is_dir() {
            return Err(fact("is not under a real directory in the checkout"));
        }
        parent.push(component);
    }
    let source = worktree.join(path);
    let source_type = in_checkout(&source)?;
    let copy_type = std::fs::symlink_metadata(copy)
        .map_err(operational(format!("cannot inspect its {name}")))?
        .file_type();
    if copy_type.is_symlink() != symlink
        || source_type.is_symlink() != symlink
        || !(symlink || copy_type.is_file() && source_type.is_file())
    {
        return Err(fact("is another kind of file than the checkout's"));
    }
    if symlink {
        let held =
            std::fs::read_link(copy).map_err(operational(format!("cannot read its {name}")))?;
        let current =
            std::fs::read_link(&source).map_err(operational(format!("cannot read {name}")))?;
        return if held == current {
            Ok(())
        } else {
            Err(fact("is another link in the checkout"))
        };
    }
    let (mut copy_file, _) = open_regular_file_no_follow(copy)
        .map_err(operational(format!("cannot open its {name}")))?;
    let (mut source_file, _) = open_regular_file_no_follow(&source)
        .map_err(operational(format!("cannot open {name} in the checkout")))?;
    let mut held = [0_u8; 64 * 1024];
    let mut current = [0_u8; 64 * 1024];
    loop {
        check_time(deadline)?;
        let read = copy_file
            .read(&mut held)
            .map_err(operational(format!("cannot read its {name}")))?;
        if read == 0 {
            return Ok(());
        }
        match source_file.read_exact(&mut current[..read]) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                return Err(fact("is not wholly in the checkout"));
            }
            Err(error) => {
                return Err(operational(format!("cannot read {name} in the checkout"))(
                    error,
                ));
            }
        }
        if held[..read] != current[..read] {
            return Err(fact("differs from the checkout"));
        }
    }
}
