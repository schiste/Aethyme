//! Names, the Git directory and build defaults of a new worktree.

use super::*;

pub(super) fn checked_git_common_dir(git_dir: &Path) -> Result<PathBuf, std::io::Error> {
    let path = git_dir.join("commondir");
    let metadata = match std::fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.file_type().is_file() => Some(metadata),
        Ok(_) => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Git commondir metadata is not a regular file",
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let Some(_metadata) = metadata else {
        return std::fs::canonicalize(git_dir);
    };
    let target = std::fs::read_to_string(path)?;
    let target = target.trim();
    if target.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Git commondir metadata is empty",
        ));
    }
    let target = Path::new(target);
    std::fs::canonicalize(if target.is_absolute() {
        target.to_path_buf()
    } else {
        git_dir.join(target)
    })
}

/// Task → worktree/branch slug: lowercase alphanumerics with dashes,
/// capped at 40 chars, never empty.
pub(crate) fn slugify(task: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = true;
    for ch in task.chars().flat_map(char::to_lowercase) {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch);
            last_dash = false;
        } else if !last_dash {
            slug.push('-');
            last_dash = true;
        }
        if slug.len() >= 40 {
            break;
        }
    }
    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() { "task".into() } else { slug }
}

/// Cargo defaults for the worktrees beneath a worktree root.
///
/// A session worktree is built a handful of times and then deleted, which
/// makes two of cargo's defaults pure cost. Incremental state exists to make
/// the *next* build of a tree cheaper and measured at 35% of a `target/` here;
/// full debug info is another large share, spent on symbols that a broker
/// session has no debugger attached to read. Gates already decline both
/// through `gates.toml`, against one capped shared cache. The worktree the
/// agent runs its own `cargo test` in had no equivalent, and that asymmetry is
/// where the disk went -- tens of gigabytes of rebuild state for trees that
/// are never rebuilt.
///
/// Placed one directory above the worktrees rather than inside one, for two
/// reasons: it is then never an untracked file in anyone's `git status`, and a
/// repository that ships its own `.cargo/config.toml` sits closer to the build
/// and keeps precedence. Anything explicit still wins -- a `CARGO_PROFILE_*`
/// environment variable, or the gates' own `CARGO_TARGET_DIR` discipline.
pub(crate) const WORKTREE_CARGO_CONFIG: &str = "\
# Written once by the Aethyme broker, for the session worktrees beside it.
#
# These trees are built a few times and then reclaimed, so they do not pay for
# rebuild state nothing will rebuild from, or for debug info nothing reads.
# Backtraces keep their file and line numbers.
#
# Delete this file to build them with cargo's defaults instead; the broker
# writes it only when it is absent.

[build]
incremental = false

[profile.dev]
debug = \"line-tables-only\"
";

/// Write [`WORKTREE_CARGO_CONFIG`] beneath `root`, unless something is already
/// there. An operator who edited or emptied it has said what they want.
pub(in super::super) fn write_worktree_build_defaults(root: &Path) -> std::io::Result<()> {
    let directory = root.join(".cargo");
    let config = directory.join("config.toml");
    match std::fs::symlink_metadata(&config) {
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    std::fs::create_dir_all(&directory)?;
    if !is_real_directory(&directory) {
        return Err(std::io::Error::other(
            "worktree Cargo defaults require a real directory",
        ));
    }
    crate::atomic_file::write_synced_if_absent(&config, WORKTREE_CARGO_CONFIG.as_bytes())?;
    // Persist a newly created .cargo entry as well as the config entry synced
    // by the shared writer. Directory syncing is supported on Unix only.
    #[cfg(unix)]
    std::fs::File::open(root)?.sync_all()?;
    Ok(())
}
