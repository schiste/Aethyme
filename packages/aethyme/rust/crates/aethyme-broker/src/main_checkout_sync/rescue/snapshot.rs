//! Snapshotting local work into commits.

use super::*;

/// Copy the real index so Git re-reads what its stat data cannot vouch for:
/// with the original's timestamp where the file system keeps real inode
/// change times, else stamped so every entry is racily clean.
fn copy_index(folder: &Path, real: &Path, copy: &Path) -> Outcome<()> {
    if crate::git::filesystem_keeps_ctime_and_inode(folder)
        && crate::git::copy_index_with_its_timestamp(real, copy).is_ok()
    {
        return Ok(());
    }
    std::fs::copy(real, copy)?;
    let stamp = std::time::UNIX_EPOCH + Duration::from_secs(1);
    std::fs::File::options()
        .write(true)
        .open(copy)?
        .set_modified(stamp)?;
    if std::fs::metadata(copy)?.modified()? > stamp {
        return Err(Refusal::new(
            "io_failed",
            "the index copy's racy timestamp was not kept",
        ));
    }
    Ok(())
}

/// One commit holding HEAD plus the staged, unstaged and untracked state.
/// Private index files only: the real index is read, never written.
pub(super) fn snapshot(ctx: &Ctx<'_>, inspection: &Inspection) -> Outcome<Snapshot> {
    let _span = crate::phase_telemetry::span("main_checkout_rescue_snapshot");
    let git_dir = crate::git::checked_worktree_git_dir(ctx.folder)?
        .ok_or_else(|| Refusal::new("inspection_failed", "the checkout has no git directory"))?;
    let real = git_dir.join("index");
    let index = ctx.private_path("rescue-snapshot");
    copy_index(ctx.folder, &real, &index)?;
    // Tracked files at their working state (modifications and deletions).
    ctx.bytes(&["add", "-u"], Some(&index), None, true)?;
    // Untracked, non-ignored files outside `.aethyme/`.
    if !inspection.saved_untracked.is_empty() {
        let mut list = Vec::new();
        for path in &inspection.saved_untracked {
            list.extend_from_slice(path.as_bytes());
            list.push(0);
        }
        let file = ctx.private_path("rescue-pathspec");
        std::fs::write(&file, &list)?;
        let argument = format!("--pathspec-from-file={}", file.display());
        ctx.bytes(
            &[
                "--literal-pathspecs",
                "add",
                "-A",
                &argument,
                "--pathspec-file-nul",
            ],
            Some(&index),
            None,
            true,
        )?;
    }
    let tree = ctx.text(&["write-tree"], Some(&index))?;
    // The staged state, when it is neither HEAD nor the final state, is the
    // snapshot's parent so it can be recovered on its own.
    let head_tree = ctx.text(
        &["rev-parse", &format!("{}^{{tree}}", inspection.head)],
        None,
    )?;
    let staged_copy = ctx.private_path("rescue-staged");
    std::fs::copy(&real, &staged_copy)?;
    let staged_tree = ctx.text(&["write-tree"], Some(&staged_copy))?;
    let mut parent = inspection.head.clone();
    if staged_tree != head_tree && staged_tree != tree {
        parent = ctx.commit(
            &staged_tree,
            &inspection.head,
            "aethyme main-checkout rescue: staged state",
        )?;
    }
    let message = format!(
        "aethyme main-checkout rescue: working tree snapshot\n\n\
         head: {}\n\
         branch: {}\n\
         upstream: {} @ {}\n\
         created_at: {}\n\
         saved: local_commits={} staged={} unstaged={} untracked={}\n",
        inspection.head,
        inspection.branch,
        inspection.upstream_ref,
        inspection.upstream_commit,
        crate::audit::format_utc_ms(crate::clock::epoch_ms()),
        inspection.ahead,
        inspection.staged.len(),
        inspection.unstaged.len(),
        inspection.saved_untracked.len(),
    );
    let commit = ctx.commit(&tree, &parent, &message)?;
    Ok(Snapshot {
        commit,
        tree,
        index,
    })
}
