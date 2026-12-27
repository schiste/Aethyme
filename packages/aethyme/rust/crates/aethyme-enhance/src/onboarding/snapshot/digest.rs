//! Digesting the source tree.

use super::*;

const GENERATED_DEPLOY_PATHS: [&str; 4] = [
    "AGENTS.md",
    "CLAUDE.md",
    ".claude/settings.local.json",
    ".claude/hooks/aethyme-load-context.sh",
];

const GENERATED_DEPLOY_PREFIXES: [&str; 7] = [
    ".aethyme/generated/",
    ".claude/skills/aethyme/",
    ".codex/skills/aethyme/",
    ".claude/skills/repo-onboarding/",
    ".codex/skills/repo-onboarding/",
    ".claude/skills/repo-act/",
    ".codex/skills/repo-act/",
];

/// Whether a path is something `enhance deploy` writes, and so must not count
/// as repository source when the onboarding digest asks "has this repository
/// changed?".
///
/// Every file `deploy` writes is consulted directly, rather than restated here.
/// Restating it is what makes this fail: adding a skill to `deploy::TARGETS`
/// then makes deploying the skill look like the repository changed, and the
/// onboarding artifact it just generated is stale the moment it lands. The two
/// hand-written lists below are for paths `deploy` does not own -- generated
/// state, and whole skill trees whose contents `deploy_skills` fills in.
pub(in crate::onboarding) fn is_generated_deploy_path(relative: &[u8]) -> bool {
    crate::artifact::TARGETS
        .iter()
        .any(|(target, _)| target.as_bytes() == relative)
        || GENERATED_DEPLOY_PATHS
            .iter()
            .any(|generated| generated.as_bytes() == relative)
        || GENERATED_DEPLOY_PREFIXES
            .iter()
            .any(|generated| relative.starts_with(generated.as_bytes()))
}

pub(in crate::onboarding) fn hash_source_entry(
    digest: &mut Sha256,
    repo_path: &Path,
    relative: &[u8],
) -> Result<(), String> {
    hash_digest_frame(digest, relative);
    let path = repo_path.join(path_buf_from_bytes(relative));
    match std::fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            digest.update(b"symlink");
            let target = std::fs::read_link(&path)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            hash_digest_frame(digest, &path_bytes(&target));
        }
        Ok(metadata) if metadata.is_file() => {
            digest.update(b"file");
            let content =
                std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
            hash_digest_frame(digest, &content);
        }
        Ok(metadata) if metadata.is_dir() => {
            // Gitlinks are tracked directory entries. Their checked-out HEAD
            // is the content identity available without traversing ignored
            // or untracked files inside the nested repository.
            digest.update(b"gitlink");
            let head = run_git_bytes(&path, &["rev-parse", "HEAD"]).unwrap_or_default();
            hash_digest_frame(digest, &head);
        }
        Ok(_) => digest.update(b"other"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            digest.update(b"missing");
        }
        Err(error) => return Err(format!("{}: {error}", path.display())),
    }
    Ok(())
}

fn hash_digest_frame(digest: &mut Sha256, bytes: &[u8]) {
    digest.update((bytes.len() as u64).to_be_bytes());
    digest.update(bytes);
}

pub(in crate::onboarding) fn collect_recursive(
    dir: &Path,
    out: &mut Vec<PathBuf>,
) -> Result<(), String> {
    // Both consumers sort the inventory. Finish each directory before
    // opening the next one so descriptor use is independent of depth.
    let mut pending = vec![dir.to_path_buf()];
    while let Some(current) = pending.pop() {
        let entries =
            std::fs::read_dir(&current).map_err(|e| format!("{}: {e}", current.display()))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("{}: {e}", current.display()))?;
            let path = entry.path();
            if entry
                .file_type()
                .map_err(|e| format!("{}: {e}", path.display()))?
                .is_dir()
            {
                pending.push(path.clone());
            }
            out.push(path);
        }
    }
    Ok(())
}
