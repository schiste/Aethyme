//! Tell Git which files of a fresh JJ checkout it has already seen.
//!
//! JJ leaves a colocated checkout's Git index without file metadata, so the
//! next Git command that refreshes the index reads and hashes every file. On
//! the busiest repository (19,107 files, 267 MB, an external volume) that was
//! a median of 288 s of a 549 s start while the disk was busy. The files were
//! written from the very commit the index holds, so their metadata is enough.
//!
//! Git still decides: a record is filled only for a file whose kind,
//! executable bit and size match its committed object, Git reads every other
//! file as before, and the `git switch` that follows checks each record.

use std::path::Path;

use gix::index::entry::{Mode, Stat};

/// Fill the metadata of every index entry of the checkout at `root` that
/// matches its file. Returns how many entries were left for Git to read.
///
/// Only for a checkout nothing but the broker has written to yet.
pub(crate) fn fill(root: &Path) -> Result<usize, String> {
    let _span = crate::phase_telemetry::span("jj_workspace_index_fill");
    let options = gix::open::Options::default().bail_if_untrusted(true);
    let repository = gix::open_opts(root, options).map_err(|error| error.to_string())?;
    let mut index = repository.open_index().map_err(|error| error.to_string())?;
    let mut left = 0;
    for (entry, path) in index.entries_mut_with_paths() {
        let stat = gix::path::from_bstr(path)
            .ok()
            .and_then(|path| matching_stat(&repository, &root.join(path), entry));
        match stat {
            Some(stat) => entry.stat = stat,
            None => left += 1,
        }
    }
    // The entries name the same objects as before, so the cached trees that
    // are written back with them stay true.
    index
        .write(gix::index::write::Options::default())
        .map_err(|error| error.to_string())?;
    Ok(left)
}

fn matching_stat(
    repository: &gix::Repository,
    file: &Path,
    entry: &gix::index::Entry,
) -> Option<Stat> {
    let found = gix::index::fs::Metadata::from_path_no_follow(file).ok()?;
    let kind_matches = match entry.mode {
        Mode::FILE => found.is_file() && !found.is_executable(),
        Mode::FILE_EXECUTABLE => found.is_file() && found.is_executable(),
        Mode::SYMLINK => found.is_symlink(),
        _ => false,
    };
    // A checkout filter or line-ending conversion changes the size.
    let size_matches = kind_matches && repository.find_header(entry.id).ok()?.size() == found.len();
    size_matches.then(|| Stat::from_fs(&found).ok()).flatten()
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::Path;

    #[test]
    fn git_accepts_the_filled_records_and_still_finds_a_real_change() {
        let root = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let output = crate::git::git_command()
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                .args(args)
                .current_dir(root.path())
                .output()
                .unwrap();
            assert!(output.status.success(), "git {args:?}: {output:?}");
            String::from_utf8(output.stdout).unwrap()
        };
        let write = |name: &str, text: &str| {
            let path = root.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap_or(Path::new("."))).unwrap();
            std::fs::write(path, text).unwrap();
        };
        git(&["init", "--quiet"]);
        write("plain", "one");
        write("nested/changed", "two");
        write("nested/script", "three");
        write("mode", "four");
        let executable = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(root.path().join("nested/script"), executable.clone()).unwrap();
        symlink("plain", root.path().join("link")).unwrap();
        git(&["add", "--all"]);
        git(&["commit", "--quiet", "--message", "base"]);
        // What JJ leaves: the right entries, without file metadata.
        std::fs::remove_file(root.path().join(".git/index")).unwrap();
        git(&["read-tree", "HEAD"]);
        assert_eq!(git(&["diff-files", "--name-only"]).lines().count(), 5);

        write("nested/changed", "two, edited");
        std::fs::set_permissions(root.path().join("mode"), executable).unwrap();
        assert_eq!(super::fill(root.path()), Ok(2));

        // `diff-files` never refreshes: it lists what has no true record.
        let unknown = git(&["diff-files", "--name-only"]);
        assert_eq!(unknown, "mode\nnested/changed\n");
        git(&["switch", "--quiet", "--create", "session", "HEAD"]);
        let status = git(&["status", "--porcelain"]);
        assert_eq!(status, " M mode\n M nested/changed\n");
        git(&["fsck", "--strict"]);
    }
}
