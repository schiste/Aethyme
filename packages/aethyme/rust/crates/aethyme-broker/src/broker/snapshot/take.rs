//! Taking one snapshot of a checkout.

use super::*;

/// Take (or reuse) the snapshot of `folder`. Writes objects and one ref,
/// nothing else; a failure leaves no ref and no private index.
pub(crate) fn snapshot_checkout_at(
    folder: &Path,
    request: &SnapshotRequest,
    deadline: Instant,
) -> Result<Snapshot, SnapshotError> {
    let _deadline = crate::git::limit_git_until(deadline);
    let _span = crate::phase_telemetry::span("checkout_snapshot");
    let ctx = Ctx::new(folder, request.orphan.as_ref())?;
    let orphan = request.orphan.is_some();
    let ref_name = snapshot_ref(request.session_id);

    // HEAD, and whether it is born or detached.
    let (head, unborn) = match &request.orphan {
        Some(orphan) => (Some(orphan.head.clone()), false),
        None => (
            ctx.probe(&["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])?,
            false,
        ),
    };
    let unborn = unborn || head.is_none();
    let (branch, detached) = if orphan {
        (None, false)
    } else {
        match ctx.probe(&["symbolic-ref", "--quiet", "--short", "HEAD"])? {
            Some(branch) => (Some(branch), false),
            None => (None, !unborn),
        }
    };
    let git_dir = if orphan {
        None
    } else {
        crate::git::checked_worktree_git_dir(folder)?
    };

    // An existing snapshot of the same state is reused.
    let existing = ctx.probe(&[
        "rev-parse",
        "--verify",
        "--quiet",
        &format!("{ref_name}^{{commit}}"),
    ])?;
    if let (Some(old), Some(head), false, false) = (&existing, &head, unborn, orphan)
        && let Some((mut snapshot, _)) = describe_existing(&ctx, old)?
        && snapshot.head == *head
        && checkout_matches_snapshot(folder, &snapshot.envelope, &snapshot.working_tree_hash)?
    {
        crate::phase_telemetry::add("checkout_snapshot_reused", Duration::ZERO);
        snapshot.reused = true;
        return Ok(snapshot);
    }

    // The base every commit hangs from.
    let (head, h_tree) = match head {
        Some(head) => {
            let tree = ctx.text(&["rev-parse", &format!("{head}^{{tree}}")], None)?;
            (head, tree)
        }
        None => {
            let empty = ctx.empty_tree()?;
            let root = ctx.commit(&empty, &[], "aethyme snapshot: unborn HEAD base")?;
            (root, empty)
        }
    };

    // An orphan has no registration, hence no index of its own: its HEAD
    // tree stands in for the listing index.
    let listing_index = if orphan {
        let index = ctx.private_index("snapshot-base");
        ctx.bytes(&["read-tree", &head], Some(&index), None, true)?;
        Some(index)
    } else {
        None
    };
    let listing = listing_index.as_deref();

    // Index flags first: `add -u` skips these entries, so their edits would
    // be dropped without a word.
    let flagged =
        flagged_index_entries(&ctx.bytes(&["ls-files", "-v", "-z"], listing, None, true)?);
    if !flagged.is_empty() {
        return Err(SnapshotError::IndexFlags {
            paths: flagged.into_iter().take(PATHS_NAMED).collect(),
        });
    }

    // Submodules next: a refusal must cost nothing.
    let stage = ctx.bytes(&["ls-files", "--stage", "-z"], listing, None, true)?;
    let unsaved = unsaved_submodules(&ctx, &stage)?;
    if !unsaved.is_empty() {
        return Err(SnapshotError::SubmoduleUnsaved { paths: unsaved });
    }

    let real_index = git_dir.as_ref().map(|dir| dir.join("index"));

    // I: the index.
    let (index_commit, unmerged) = {
        let _span = crate::phase_telemetry::span("checkout_snapshot_index");
        let unmerged = !orphan
            && !ctx
                .bytes(&["ls-files", "-u", "-z"], None, None, true)?
                .is_empty();
        let tree = match &real_index {
            Some(real) if !unmerged && real.is_file() => {
                let copy = ctx.private_index("snapshot-index");
                std::fs::copy(real, &copy)?;
                ctx.text(&["write-tree"], Some(&copy))?
            }
            _ => h_tree.clone(),
        };
        let commit = ctx.commit(&tree, &[&head], "aethyme snapshot: index")?;
        (commit, unmerged)
    };

    // U: the untracked, non-ignored files.
    let (untracked_commit, pathspecs) = {
        let _span = crate::phase_telemetry::span("checkout_snapshot_untracked");
        let listed = ctx.bytes(
            &["ls-files", "--others", "--exclude-standard", "-z"],
            listing,
            None,
            true,
        )?;
        let pathspecs = crate::git::untracked_hash_pathspecs(&listed)?;
        // `ls-files --others` names an untracked nested repository as a
        // directory, and `add -A` would record only a gitlink: its files and
        // commits would be lost. Looked at by name only, never entered.
        let nested = pathspecs
            .split(|byte| *byte == 0)
            .filter(|path| !path.is_empty())
            .map(path_from_bytes)
            .filter(|relative| {
                let folder = ctx.folder.join(relative);
                std::fs::symlink_metadata(&folder).is_ok_and(|meta| meta.is_dir())
                    && std::fs::symlink_metadata(folder.join(".git")).is_ok()
            })
            .map(|relative| relative.display().to_string())
            .take(PATHS_NAMED)
            .collect::<Vec<_>>();
        if !nested.is_empty() {
            return Err(SnapshotError::NestedRepository { paths: nested });
        }
        let mut total = 0_u64;
        let mut sizes: Vec<(u64, String)> = Vec::new();
        for path in pathspecs.split(|byte| *byte == 0).filter(|p| !p.is_empty()) {
            let relative = path_from_bytes(path);
            if let Ok(metadata) = std::fs::symlink_metadata(folder.join(&relative))
                && metadata.is_file()
            {
                total = total.saturating_add(metadata.len());
                sizes.push((metadata.len(), relative.display().to_string()));
            }
        }
        if total > UNTRACKED_MAX_BYTES {
            sizes.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            return Err(SnapshotError::TooLarge {
                bytes: total,
                largest: sizes
                    .into_iter()
                    .take(LARGEST_PATHS_NAMED)
                    .map(|(size, path)| (path, size))
                    .collect(),
            });
        }
        let commit = if pathspecs.is_empty() {
            None
        } else {
            let index = ctx.private_index("snapshot-untracked");
            let file = ctx.private_index("snapshot-pathspec");
            std::fs::write(&file, &pathspecs)?;
            add_pathspecs(&ctx, &index, &file)?;
            let tree = ctx.text(&["write-tree"], Some(&index))?;
            Some(ctx.commit(&tree, &[], "aethyme snapshot: untracked files")?)
        };
        (commit, pathspecs)
    };

    // W: the tracked working state, and the full tree the hash names, built
    // by the helpers `working_tree_hash_of` uses.
    let (worktree_commit, full_tree) = {
        let _span = crate::phase_telemetry::span("checkout_snapshot_tree");
        let index = match listing_index {
            Some(index) => index,
            None => working_state_index(
                &ctx,
                real_index.as_deref(),
                (!unborn).then_some(head.as_str()),
            )?,
        };
        working_state_trees(&ctx, &index, &pathspecs, |tracked_tree| {
            let mut parents = vec![head.as_str(), index_commit.as_str()];
            if let Some(untracked) = &untracked_commit {
                parents.push(untracked);
            }
            let branch_text = branch.as_deref().unwrap_or("(no branch)");
            ctx.commit(
                tracked_tree,
                &parents,
                &format!("WIP on {branch_text}: aethyme checkout snapshot"),
            )
        })?
    };

    // E: the envelope.
    let (envelope, pins) = {
        let pins = match &git_dir {
            Some(dir) => collect_pins(&ctx, dir, &head)?,
            None => Vec::new(),
        };
        let files = git_dir
            .as_ref()
            .map(|dir| collect_state_files(dir, unmerged))
            .unwrap_or_default();
        let tree = state_tree(&ctx, &files)?;
        let chained = pin_parents(&ctx, &pins)?;
        let mut parents = vec![worktree_commit.as_str()];
        parents.extend(chained.iter().map(String::as_str));
        let mut flags = Vec::new();
        if detached {
            flags.push("detached");
        }
        if unborn {
            flags.push("unborn");
        }
        if unmerged {
            flags.push("unmerged");
        }
        if orphan {
            flags.push("orphan");
        }
        let message = format!(
            "aethyme checkout snapshot v1\n\n\
             session: {}\n\
             working_tree_hash: {full_tree}\n\
             head: {head}\n\
             branch: {}\n\
             close_reason: {}\n\
             created_at: {}\n\
             flags: {}\n\
             index_commit: {index_commit}\n\
             untracked_commit: {}\n",
            request.session_id,
            branch
                .as_deref()
                .unwrap_or(if unborn { "unborn" } else { "detached" }),
            request.close_reason.replace(['\n', '\r'], " "),
            crate::clock::epoch_ms(),
            flags.join(","),
            untracked_commit.as_deref().unwrap_or("none"),
        );
        (ctx.commit(&tree, &parents, &message)?, pins.len())
    };

    // The ref.
    {
        let _span = crate::phase_telemetry::span("checkout_snapshot_ref");
        let transaction = match &existing {
            Some(old) => format!("update {ref_name} {envelope} {old}\n"),
            None => format!("create {ref_name} {envelope}\n"),
        };
        ctx.bytes(
            &["update-ref", "--stdin"],
            None,
            Some(transaction.as_bytes()),
            false,
        )?;
    }
    crate::phase_telemetry::add("checkout_snapshot_created", Duration::ZERO);
    Ok(Snapshot {
        envelope,
        worktree_commit,
        head,
        working_tree_hash: full_tree,
        reused: false,
        pins,
        detached,
        unborn,
        unmerged,
    })
}
