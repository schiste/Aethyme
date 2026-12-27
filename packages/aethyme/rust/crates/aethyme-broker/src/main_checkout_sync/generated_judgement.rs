//! Whether local changes are generated files that may be replaced.

use super::*;

/// Sort `overlaps` (tracked paths changed both locally and by the move to
/// `to`). A path is replaceable only when its working bytes are proven, never
/// by its path alone:
///
/// - `matches_target`: the bytes are already what the update brings;
/// - `unedited_generated_policy`: `AGENTS.md`/`CLAUDE.md` whose generated
///   receipt still hashes its whole body;
/// - `current_template`: a static deploy target byte-equal to this binary's
///   render;
/// - `recorded_in_history`: a generated file whose exact bytes were committed
///   at that path in the default branch's history, so replacing them loses
///   nothing.
///
/// - `declared_regenerable`: an unstaged modification of a tracked file the
///   owner declared in `[main_checkout] regenerable_outputs` (owner policy:
///   the declaration is the proof, since only the repository knows which
///   files its tooling rewrites). Never under `.aethyme/`.
///
/// `.aethyme/config.toml` qualifies only by `matches_target`.
///
/// Anything else holds: a non-generated path (`not_generated`), a staged
/// change (`staged`), a deleted or unreadable file (`unreadable`), edited
/// generated output (`edited`), or owner edits to the policy file
/// (`owner_edits`).
pub(crate) fn judge_generated(
    checkout: &GitRepo,
    main_root: &Path,
    to: &str,
    overlaps: &[String],
    regenerable: &[String],
) -> GeneratedJudgement {
    let mut judgement = GeneratedJudgement::default();
    if overlaps.is_empty() {
        return judgement;
    }
    let staged = checkout.index_paths_differing_from("HEAD").ok();
    for path in overlaps {
        let reason = judge_one(checkout, main_root, to, path, staged.as_ref(), regenerable);
        match reason {
            Ok(replacement) => {
                crate::phase_telemetry::add("main_checkout_generated_recognized", Duration::ZERO);
                if replacement.proof == "declared_regenerable" {
                    crate::phase_telemetry::add(
                        "main_checkout_regenerable_recognized",
                        Duration::ZERO,
                    );
                }
                judgement.replace.push(replacement);
            }
            Err(why) => {
                crate::phase_telemetry::add(
                    match why {
                        "not_generated" => "main_checkout_overlap_not_generated",
                        "staged" => "main_checkout_generated_held_staged",
                        "edited" => "main_checkout_generated_held_edited",
                        "owner_edits" => "main_checkout_generated_held_owner_edits",
                        _ => "main_checkout_generated_held_unreadable",
                    },
                    Duration::ZERO,
                );
                judgement.held.push((path.clone(), why));
            }
        }
    }
    judgement
}

fn judge_one(
    checkout: &GitRepo,
    main_root: &Path,
    to: &str,
    path: &str,
    staged: Option<&std::collections::BTreeSet<String>>,
    regenerable: &[String],
) -> Result<Replacement, &'static str> {
    let policy_file = path == OWNER_POLICY_PATH;
    let generated = aethyme_enhance::deploy::is_generated_artifact_path(path);
    let declared = is_declared_regenerable(regenerable, path);
    if !policy_file && !generated && !declared {
        return Err("not_generated");
    }
    match staged {
        Some(staged) if staged.contains(path) => return Err("staged"),
        None => return Err("unreadable"),
        Some(_) => {}
    }
    let metadata = main_root
        .join(path)
        .symlink_metadata()
        .map_err(|_| "unreadable")?;
    if !metadata.file_type().is_file() {
        return Err("unreadable");
    }
    let blob = checkout
        .hash_working_files(&[path.to_string()])
        .ok()
        .and_then(|ids| ids.into_iter().next())
        .ok_or("unreadable")?;
    let proven = |proof| {
        Ok(Replacement {
            path: path.to_string(),
            blob: blob.clone(),
            proof,
        })
    };
    if checkout.blob_at(to, path).as_deref() == Some(blob.as_str()) {
        return proven("matches_target");
    }
    // Owner policy is never replaced on other evidence: an owner may have
    // set it back to an older committed version on purpose.
    if policy_file {
        return Err("owner_edits");
    }
    if !generated {
        // Declared by the owner: the declaration is the proof.
        return proven("declared_regenerable");
    }
    {
        let content = std::fs::read_to_string(main_root.join(path)).map_err(|_| "unreadable")?;
        if matches!(path, "AGENTS.md" | "CLAUDE.md")
            && aethyme_enhance::agents::is_unedited_generated_policy(&content)
        {
            return proven("unedited_generated_policy");
        }
        if aethyme_enhance::deploy::generated_artifact_contents(path).contains(&content) {
            return proven("current_template");
        }
    }
    match checkout.recorded_blobs(to, path, RECORDED_HISTORY_DEPTH) {
        Ok(blobs) if blobs.contains(&blob) => proven("recorded_in_history"),
        Ok(_) if declared => proven("declared_regenerable"),
        Ok(_) => Err("edited"),
        Err(_) => Err("unreadable"),
    }
}

/// Whether the owner declared `path` regenerable. Never a path under
/// `.aethyme/`, whose files are owner policy or the broker's own state.
fn is_declared_regenerable(globs: &[String], path: &str) -> bool {
    !path.starts_with(".aethyme/")
        && globs
            .iter()
            .any(|glob| crate::review_trigger::path_matches(glob, path))
}

/// What to tell the owner when generated files still hold the move.
pub(super) fn generated_hold_advice(quoted_root: &str, held: &[(String, &'static str)]) -> String {
    let named = held
        .iter()
        .filter(|(_, why)| *why != "not_generated")
        .map(|(path, why)| format!("{path} ({why})"))
        .collect::<Vec<_>>();
    if named.is_empty() {
        return String::new();
    }
    format!(
        ". Generated files that cannot be proven unedited: {}. Move any edit you want to keep into .aethyme/overrides/ (never into the generated file), commit generated output from a session worktree (`aethyme deploy --generated-only --repo <worktree>`), then discard the local copies with `git -C {quoted_root} restore -- <path>`; `.aethyme/config.toml` is owner policy: commit or restore your edits there yourself",
        named.join(", ")
    )
}
