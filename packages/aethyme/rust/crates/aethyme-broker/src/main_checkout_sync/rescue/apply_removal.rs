//! Applying a rescue: moves the branch and removes saved files.

use super::*;

pub(super) fn apply(
    checkout: &GitRepo,
    ctx: &Ctx<'_>,
    main_root: &Path,
    inspection: &Inspection,
    mut report: RescueReport,
    hook: &mut dyn FnMut(Stage),
) -> RescueReport {
    let reference = format!("refs/heads/{}", inspection.name);
    // Everything before the reset changes nothing but the new branch and
    // bundle; a refusal takes both back and drops the marker.
    let snapshot = match snapshot(ctx, inspection) {
        Ok(snapshot) => snapshot,
        Err(refusal) => {
            clear_marker(main_root);
            return finish(report.refused(refusal));
        }
    };
    report.rescue.snapshot_commit = Some(snapshot.commit.clone());
    report.rescue.snapshot_tree = Some(snapshot.tree.clone());
    if let Err(refusal) = create_branch(ctx, &reference, &snapshot.commit) {
        clear_marker(main_root);
        return finish(report.refused(refusal));
    }
    hook(Stage::AfterSnapshot);
    let refuse_before_reset = |report: RescueReport, refusal: Refusal, bundle: Option<&Path>| {
        withdraw(ctx, &reference, &snapshot.commit, bundle);
        clear_marker(main_root);
        let mut report = report.refused(refusal);
        report.rescue = Rescued::default();
        report
    };
    if let Err(refusal) = verify(ctx, &snapshot) {
        return finish(refuse_before_reset(report, refusal, None));
    }
    let bundle = match write_bundle(ctx, inspection, &reference) {
        Ok(bundle) => bundle,
        Err(refusal) => return finish(refuse_before_reset(report, refusal, None)),
    };
    hook(Stage::AfterBundle);
    // One last look, immediately before the move: nothing may have changed
    // since the verification.
    let still = checkout.head_commit().ok().as_deref() == Some(inspection.head.as_str())
        && checkout.current_branch().ok().as_deref() == Some(inspection.branch.as_str());
    if !still {
        return finish(refuse_before_reset(
            report,
            Refusal::new("changed_during_preflight", "HEAD moved after the snapshot"),
            Some(&bundle),
        ));
    }
    if let Err(refusal) = verify(ctx, &snapshot) {
        return finish(refuse_before_reset(report, refusal, Some(&bundle)));
    }
    report.rescue.bundle = Some(bundle.to_string_lossy().into_owned());
    report.recovery = recovery_commands(main_root, inspection, &bundle);
    hook(Stage::BeforeReset);

    let reset = {
        let _span = crate::phase_telemetry::span("main_checkout_rescue_reset");
        checkout.reset_hard_for_rescue(&inspection.upstream_commit, MOVE_BUDGET)
    };
    if let Err(error) = reset {
        // Prove the checkout untouched before dropping the marker.
        let unmoved = checkout.head_commit().ok().as_deref() == Some(inspection.head.as_str())
            && verify(ctx, &snapshot).is_ok();
        if unmoved {
            clear_marker(main_root);
            report.notes.push(format!(
                "the checkout was not changed; the rescue branch {} and its bundle were kept",
                inspection.name
            ));
            return finish(report.refused(Refusal::new("git_refused", first_line(&error))));
        }
        report.outcome = "interrupted";
        report.refusal = Some(Refusal::new(
            "interrupted",
            format!(
                "the reset failed part way ({}); every local change is saved on {}, and the move marker was left for inspection",
                first_line(&error),
                inspection.name
            ),
        ));
        return finish(report);
    }
    if checkout.head_commit().ok().as_deref() != Some(inspection.upstream_commit.as_str()) {
        report.outcome = "interrupted";
        report.refusal = Some(Refusal::new(
            "interrupted",
            "the reset finished but HEAD is not at the upstream; the move marker was left for inspection",
        ));
        return finish(report);
    }
    clear_marker(main_root);
    report.moved_to = Some(inspection.upstream_commit.clone());

    let (removed, kept) = remove_saved_untracked(ctx, inspection, &snapshot);
    report.removed_untracked = removed;
    report.kept_untracked = Listed::of(&kept);
    record_outcome(main_root, inspection);
    report.outcome = "rescued";
    report.notes.push(
        "nothing was pushed; ignored files and the broker's own state under .aethyme/ were not touched"
            .into(),
    );
    finish(report)
}

/// After the reset, remove each saved untracked file whose exact path and
/// content the snapshot holds (the batched `git cat-file -e <snap>:<path>`
/// plus a content comparison). Anything else stays. Returns the number
/// removed and the paths kept.
fn remove_saved_untracked(
    ctx: &Ctx<'_>,
    inspection: &Inspection,
    snapshot: &Snapshot,
) -> (u64, Vec<String>) {
    let _span = crate::phase_telemetry::span("main_checkout_rescue_clean");
    let mut kept: Vec<String> = Vec::new();
    // Paths the reset made tracked (the upstream added them) are not
    // untracked any more.
    let tracked_now: HashSet<String> = ctx
        .bytes(&["ls-files", "-z"], None, None, false)
        .map(|bytes| nul_paths(&bytes).into_iter().collect())
        .unwrap_or_default();
    let mut candidates: Vec<&String> = Vec::new();
    for path in &inspection.saved_untracked {
        if tracked_now.contains(path) {
            continue;
        }
        let plain_file = !path.contains('\n')
            && std::fs::symlink_metadata(ctx.folder.join(path)).is_ok_and(|m| m.is_file());
        if plain_file {
            candidates.push(path);
        } else if std::fs::symlink_metadata(ctx.folder.join(path)).is_ok() {
            kept.push(path.clone());
        }
    }
    if candidates.is_empty() {
        return (0, kept);
    }
    let specs: String = candidates
        .iter()
        .map(|path| format!("{}:{path}\n", snapshot.commit))
        .collect();
    let in_snapshot = ctx
        .bytes(
            &["cat-file", "--batch-check=%(objectname) %(objecttype)"],
            None,
            Some(specs.as_bytes()),
            false,
        )
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
    let listing: String = candidates.iter().map(|path| format!("{path}\n")).collect();
    let on_disk = ctx
        .bytes(
            &["hash-object", "--stdin-paths"],
            None,
            Some(listing.as_bytes()),
            true,
        )
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
    let (Ok(in_snapshot), Ok(on_disk)) = (in_snapshot, on_disk) else {
        kept.extend(candidates.iter().map(|path| (*path).clone()));
        return (0, kept);
    };
    let (snapshot_lines, disk_lines): (Vec<&str>, Vec<&str>) =
        (in_snapshot.lines().collect(), on_disk.lines().collect());
    if snapshot_lines.len() != candidates.len() || disk_lines.len() != candidates.len() {
        kept.extend(candidates.iter().map(|path| (*path).clone()));
        return (0, kept);
    }
    let mut removed = 0_u64;
    for (index, path) in candidates.iter().enumerate() {
        let held = snapshot_lines[index]
            .strip_suffix(" blob")
            .is_some_and(|oid| oid == disk_lines[index]);
        if held && std::fs::remove_file(ctx.folder.join(path)).is_ok() {
            removed += 1;
            // Directories the removal emptied; `remove_dir` refuses any that
            // still hold something.
            let mut directory = ctx.folder.join(path);
            while directory.pop() && directory != ctx.folder {
                if std::fs::remove_dir(&directory).is_err() {
                    break;
                }
            }
        } else {
            kept.push((*path).clone());
        }
    }
    (removed, kept)
}
