use std::fs;
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::process::Command;

mod git;
mod materialize;
mod paths;
mod rules;
use git::{git_root, linguist_generated_paths};
#[cfg(test)]
use materialize::{create_private_dir, write_copy};
use paths::{bytes_to_path, split_nul_paths};
use rules::{is_generated, is_safe_relative_path, is_vendored_path};

#[derive(Debug)]
pub struct TrackedSnapshot {
    source_root: PathBuf,
    materialized_root: PathBuf,
    pub tracked_file_count: usize,
    pub relevant_file_count: usize,
    pub excluded_vendored_count: usize,
    pub excluded_generated_count: usize,
    pub excluded_non_regular_count: usize,
    relative_paths: Vec<PathBuf>,
}

/// Which tracked files the snapshot leaves out as generated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GeneratedFiles {
    /// Leave out files whose name or contents mark them as generated, and
    /// files the repository marks `linguist-generated` in `.gitattributes`.
    Exclude,
    /// Keep every tracked file, so suppressed findings can be reviewed.
    Include,
}

impl TrackedSnapshot {
    pub fn source_root(&self) -> &Path {
        &self.source_root
    }

    pub fn root(&self) -> &Path {
        &self.materialized_root
    }

    pub fn relative_paths(&self) -> &[PathBuf] {
        &self.relative_paths
    }
}

impl Drop for TrackedSnapshot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.materialized_root);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(root: &Path, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    #[test]
    fn materializes_only_tracked_relevant_regular_files() {
        let root = std::env::temp_dir().join(format!(
            "aethyme-quality-tracked-snapshot-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("vendor/pkg")).unwrap();
        git(&root, &["init", "-q"]);
        fs::write(root.join("src/lib.rs"), "pub fn answer() -> u8 { 42 }\n").unwrap();
        fs::write(
            root.join("generated.ts"),
            "// DO NOT EDIT\nexport const x = 1;\n",
        )
        .unwrap();
        fs::write(
            root.join("vendor/pkg/code.ts"),
            "export const vendored = true;\n",
        )
        .unwrap();
        fs::write(root.join(".gitignore"), "ignored.tsx\n").unwrap();
        fs::write(root.join("ignored.tsx"), "<button>ignored</button>\n").unwrap();
        fs::write(root.join("scratch.tsx"), "<button>untracked</button>\n").unwrap();
        git(
            &root,
            &[
                "add",
                ".gitignore",
                "src/lib.rs",
                "generated.ts",
                "vendor/pkg/code.ts",
            ],
        );

        let snapshot = TrackedSnapshot::materialize(&root).unwrap();
        assert_eq!(snapshot.tracked_file_count, 4);
        assert_eq!(snapshot.relevant_file_count, 2);
        assert_eq!(snapshot.excluded_generated_count, 1);
        assert_eq!(snapshot.excluded_vendored_count, 1);
        assert_eq!(
            snapshot.relative_paths(),
            &[PathBuf::from(".gitignore"), PathBuf::from("src/lib.rs")]
        );
        assert!(snapshot.root().join("src/lib.rs").is_file());
        assert!(!snapshot.root().join("ignored.tsx").exists());
        assert!(!snapshot.root().join("scratch.tsx").exists());

        drop(snapshot);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn linguist_generated_files_are_excluded_unless_included() {
        let root = std::env::temp_dir().join(format!(
            "aethyme-quality-linguist-generated-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("results")).unwrap();
        git(&root, &["init", "-q"]);
        fs::write(root.join("notes.md"), "hand-written\n").unwrap();
        fs::write(root.join("results/run.json"), "{}\n").unwrap();
        fs::write(root.join("results/kept.json"), "{}\n").unwrap();
        fs::write(root.join("client.ts"), "// @generated\nexport {};\n").unwrap();
        fs::write(
            root.join(".gitattributes"),
            "results/** linguist-generated\nresults/kept.json -linguist-generated\n",
        )
        .unwrap();
        git(&root, &["add", "."]);

        let snapshot = TrackedSnapshot::materialize(&root).unwrap();
        assert_eq!(snapshot.excluded_generated_count, 2);
        assert_eq!(
            snapshot.relative_paths(),
            &[
                PathBuf::from(".gitattributes"),
                PathBuf::from("notes.md"),
                PathBuf::from("results/kept.json"),
            ]
        );

        let included = TrackedSnapshot::materialize_with(&root, GeneratedFiles::Include).unwrap();
        assert_eq!(included.excluded_generated_count, 0);
        for kept in ["results/run.json", "client.ts"] {
            assert!(
                included.relative_paths().contains(&PathBuf::from(kept)),
                "{kept} must be inspected with GeneratedFiles::Include"
            );
        }

        drop(snapshot);
        drop(included);
        let _ = fs::remove_dir_all(&root);
    }

    fn repository(tag: &str) -> PathBuf {
        let root = crate::testsupport::tmpdir(tag);
        git(&root, &["init", "-q"]);
        root
    }

    fn error_of(root: &Path) -> String {
        TrackedSnapshot::materialize(root).unwrap_err()
    }

    #[test]
    fn a_directory_outside_git_and_a_damaged_index_are_errors() {
        let plain = crate::testsupport::tmpdir("snapshot-no-git");
        assert_eq!(
            error_of(&plain),
            "quality inspection requires a Git working tree"
        );
        let message = linguist_generated_paths(&plain, b"a\0").unwrap_err();
        assert!(
            message.starts_with("could not read generated-file attributes: "),
            "{message}"
        );

        let damaged = repository("snapshot-damaged-index");
        fs::write(damaged.join(".git/index"), "not an index").unwrap();
        let message = error_of(&damaged);
        assert!(
            message.starts_with("could not list tracked files: "),
            "{message}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn deleted_and_linked_entries_are_counted_and_unreadable_ones_fail() {
        use std::os::unix::fs::PermissionsExt;
        let root = repository("snapshot-entries");
        fs::write(root.join("gone.md"), "g\n").unwrap();
        fs::write(root.join("kept.md"), "k\n").unwrap();
        std::os::unix::fs::symlink("kept.md", root.join("link.md")).unwrap();
        git(&root, &["add", "-A"]);
        fs::remove_file(root.join("gone.md")).unwrap();
        let snapshot = TrackedSnapshot::materialize(&root).unwrap();
        assert_eq!(snapshot.excluded_non_regular_count, 2);
        assert_eq!(snapshot.relative_paths(), [PathBuf::from("kept.md")]);

        let kept = root.join("kept.md");
        fs::set_permissions(&kept, fs::Permissions::from_mode(0o000)).unwrap();
        let message = error_of(&root);
        fs::set_permissions(&kept, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(
            message.starts_with("could not read tracked file kept.md: "),
            "{message}"
        );
    }

    #[test]
    fn an_index_entry_that_leaves_the_repository_is_not_read() {
        let root = repository("snapshot-escape");
        fs::create_dir_all(root.join("zz")).unwrap();
        fs::write(root.join("zz/x"), "x\n").unwrap();
        git(&root, &["add", "-A"]);
        // git refuses to add such a path, but reads one from an edited index.
        let mut index = fs::read(root.join(".git/index")).unwrap();
        let at = index.windows(4).position(|w| w == b"zz/x").unwrap();
        index[at..at + 4].copy_from_slice(b"../x");
        fs::write(root.join(".git/index"), index).unwrap();
        let snapshot = TrackedSnapshot::materialize_with(&root, GeneratedFiles::Include).unwrap();
        assert_eq!(snapshot.excluded_non_regular_count, 1);
        assert!(snapshot.relative_paths().is_empty());
    }

    #[test]
    fn path_rules_ignore_non_name_components_and_know_generated_names() {
        assert!(!is_vendored_path(Path::new("../src")));
        assert!(is_generated(Path::new("api_pb2.py"), b""));
    }

    #[test]
    fn a_copy_that_cannot_be_written_names_what_failed() {
        let root = crate::testsupport::tmpdir("snapshot-write");
        fs::write(root.join("file"), "x").unwrap();
        let message = write_copy(&root, Path::new("file/below"), b"x").unwrap_err();
        assert!(
            message.starts_with("could not create snapshot directory "),
            "{message}"
        );
        fs::create_dir(root.join("directory")).unwrap();
        let message = write_copy(&root, Path::new("directory"), b"x").unwrap_err();
        assert!(
            message.starts_with("could not materialize tracked file directory: "),
            "{message}"
        );
    }

    #[test]
    #[cfg(unix)]
    fn the_snapshot_root_is_private_to_its_owner() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::testsupport::tmpdir("snapshot-mode");
        git(&root, &["init", "-q"]);
        let snapshot = TrackedSnapshot::materialize(&root).unwrap();
        let copy = snapshot.root().to_path_buf();
        let mode = fs::metadata(&copy).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        drop(snapshot);
        assert!(!copy.exists());
    }

    #[test]
    fn an_existing_snapshot_root_is_refused() {
        let root = crate::testsupport::tmpdir("snapshot-existing");
        let error = create_private_dir(&root).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
    }
}
