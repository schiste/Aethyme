//! Patch generation and application (port of `src/autofixers/patch.py`).
//!
//! `FilePatch` holds a proposed whole-file rewrite and renders it as a
//! unified diff; `PatchGenerator` collects patches, runs them past the
//! safety engine, and executes the dry-run / apply flow including the
//! approval gate.

use super::safety::{RiskLevel, SafetyEngine, ValidationResult};
#[cfg(test)]
use std::path::Path;
use std::path::PathBuf;

mod collect;
mod contained;
mod execute;
mod file_patch;
mod report;
#[cfg(test)]
use collect::relative_to;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchMode {
    DryRun,
    Apply,
    Pr,
}

impl PatchMode {
    pub fn as_str(self) -> &'static str {
        match self {
            PatchMode::DryRun => "dry_run",
            PatchMode::Apply => "apply",
            PatchMode::Pr => "pr",
        }
    }
}

/// Port of `FilePatch.get_summary()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchSummary {
    pub file: String,
    pub fix_type: String,
    pub risk_level: RiskLevel,
    pub lines_added: i64,
    pub size_change: i64,
    pub has_changes: bool,
}

/// A proposed rewrite of a single file.
#[derive(Debug, Clone)]
pub struct FilePatch {
    pub file_path: PathBuf,
    pub original_content: String,
    pub new_content: String,
    pub fix_type: String,
    pub risk_level: RiskLevel,
    pub validation: Option<ValidationResult>,
}

/// Result of `PatchGenerator::apply`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApplyOutcome {
    /// Python `{"status": "requires_approval", ...}` — nothing written.
    RequiresApproval {
        message: String,
        patches: Vec<PatchSummary>,
    },
    /// Python `{"status": "success" | "partial", ...}`. Per-file
    /// failure tolerance is preserved: every patch is attempted, and a
    /// single failure downgrades the status to "partial" rather than
    /// aborting the run.
    Executed {
        status: &'static str,
        applied: Vec<String>,
        failed: Vec<String>,
    },
}

/// Port of `PatchGenerator.get_summary()`. `by_fix_type` keeps
/// first-seen insertion order (Python dict semantics) because it is
/// rendered verbatim to stdout and into the PR body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratorSummary {
    pub total_files: i64,
    pub total_low_risk: i64,
    pub total_medium_risk: i64,
    pub total_high_risk: i64,
    pub by_fix_type: Vec<(String, i64)>,
    pub requires_approval: i64,
}

pub struct PatchGenerator {
    pub repo_path: PathBuf,
    pub safety_engine: SafetyEngine,
    pub patches: Vec<FilePatch>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testsupport::tmpdir;
    use std::fs;

    fn generator(root: &Path) -> PatchGenerator {
        PatchGenerator::new(root, SafetyEngine::new())
    }

    // ── FilePatch ────────────────────────────────────────────────────

    #[test]
    fn generates_diff() {
        let patch = FilePatch::new(
            PathBuf::from("test.py"),
            "line1\nline2\nline3".to_string(),
            "line1\nline2 modified\nline3".to_string(),
            "test_fix".to_string(),
            RiskLevel::Low,
        );
        let diff = patch.generate_diff();
        assert!(diff.contains("--- a/test.py"));
        assert!(diff.contains("+++ b/test.py"));
        assert_eq!(
            diff,
            "--- a/test.py\n+++ b/test.py\n@@ -1,3 +1,3 @@\n line1\n-line2\n+line2 modified\n line3\n\\ No newline at end of file\n"
        );
    }

    #[test]
    fn get_summary_reports_python_fields() {
        let patch = FilePatch::new(
            PathBuf::from("test.py"),
            "original".to_string(),
            "modified".to_string(),
            "format_fix".to_string(),
            RiskLevel::Medium,
        );
        let summary = patch.get_summary();
        assert_eq!(summary.file, "test.py");
        assert_eq!(summary.fix_type, "format_fix");
        assert_eq!(summary.risk_level.as_str(), "medium");
        assert!(summary.has_changes);
        assert_eq!(summary.lines_added, 0);
        assert_eq!(summary.size_change, 0);
    }

    #[test]
    fn apply_writes_absolute_paths_without_a_repo_root() {
        let tmp = tmpdir("patch-apply-abs");
        let file_path = tmp.join("test.txt");
        fs::write(&file_path, "original content").unwrap();
        let patch = FilePatch::new(
            file_path.clone(),
            "original content".to_string(),
            "new content".to_string(),
            "test_fix".to_string(),
            RiskLevel::Low,
        );
        assert!(patch.apply(None));
        assert_eq!(fs::read_to_string(&file_path).unwrap(), "new content");
        // With a repo root the path has to lie inside it.
        assert!(patch.apply(Some(&tmp)));
        assert!(!patch.apply(Some(Path::new("/nonexistent"))));
    }

    #[test]
    fn apply_reports_failure_instead_of_panicking() {
        let patch = FilePatch::new(
            PathBuf::from("/nonexistent-dir-xyz/file.txt"),
            "a".to_string(),
            "b".to_string(),
            "test_fix".to_string(),
            RiskLevel::Low,
        );
        assert!(!patch.apply(None));
    }

    // ── PatchGenerator ───────────────────────────────────────────────

    #[test]
    fn add_patch_with_changes() {
        let tmp = tmpdir("patch-add");
        let mut pg = generator(&tmp);
        let file_path = tmp.join("test.py");
        fs::write(&file_path, "original").unwrap();
        assert!(
            pg.add_patch(&file_path, "original", "modified", "test_fix")
                .is_some()
        );
        assert_eq!(pg.patches.len(), 1);
        // Stored relative to the repo root.
        assert_eq!(pg.patches[0].file_path, PathBuf::from("test.py"));
    }

    #[test]
    fn a_second_patch_to_the_same_file_fails_instead_of_overwriting() {
        let tmp = tmpdir("patch-stale");
        let mut pg = generator(&tmp);
        let file_path = tmp.join("test.py");
        fs::write(&file_path, "original").unwrap();
        // Two fixers each read the untouched file, as a full fix run does.
        assert!(
            pg.add_patch(&file_path, "original", "first", "test_fix")
                .is_some()
        );
        assert!(
            pg.add_patch(&file_path, "original", "second", "test_fix")
                .is_some()
        );
        match pg.apply(true) {
            ApplyOutcome::Executed {
                applied, failed, ..
            } => {
                assert_eq!(applied.len(), 1, "{applied:?}");
                assert_eq!(failed.len(), 1, "{failed:?}");
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
        assert_eq!(fs::read_to_string(&file_path).unwrap(), "first");
    }

    #[test]
    fn skips_patch_without_changes() {
        let tmp = tmpdir("patch-nochange");
        let mut pg = generator(&tmp);
        let file_path = tmp.join("test.py");
        fs::write(&file_path, "content").unwrap();
        assert!(
            pg.add_patch(&file_path, "content", "content", "test_fix")
                .is_none()
        );
        assert!(pg.patches.is_empty());
    }

    #[test]
    fn skips_generated_files() {
        let tmp = tmpdir("patch-generated");
        let mut pg = generator(&tmp);
        let file_path = tmp.join("generated.gen.py");
        fs::write(&file_path, "original").unwrap();
        assert!(
            pg.add_patch(&file_path, "original", "modified", "test_fix")
                .is_none()
        );
        assert!(pg.patches.is_empty());
    }

    #[test]
    fn skips_files_outside_the_repo() {
        let tmp = tmpdir("patch-outside");
        let other = tmpdir("patch-outside-other");
        let mut pg = generator(&tmp);
        let file_path = other.join("test.py");
        fs::write(&file_path, "original").unwrap();
        assert!(
            pg.add_patch(&file_path, "original", "modified", "test_fix")
                .is_none()
        );
        assert!(pg.patches.is_empty());
    }

    #[test]
    fn unsafe_validation_escalates_low_to_medium_only() {
        let tmp = tmpdir("patch-escalate");
        let mut pg = generator(&tmp);
        // New file: "" -> content trips the doubling check, so a
        // docs_regen (nominally low) lands as medium.
        let doc = tmp.join("FOLDER.md");
        pg.add_patch(&doc, "", "# docs\n", "docs_regen").unwrap();
        assert_eq!(pg.patches[0].risk_level, RiskLevel::Medium);
        assert!(!pg.patches[0].validation.as_ref().unwrap().safe);

        // A high-risk file is NOT downgraded or re-escalated.
        let manifest = tmp.join("package.json");
        pg.add_patch(&manifest, "", "{}\n", "docs_regen").unwrap();
        assert_eq!(pg.patches[1].risk_level, RiskLevel::High);
    }

    #[test]
    fn safe_low_risk_change_stays_low() {
        let tmp = tmpdir("patch-low");
        let mut pg = generator(&tmp);
        let doc = tmp.join("README.md");
        pg.add_patch(&doc, "aaaa\n", "bbbb\n", "docs_regen")
            .unwrap();
        assert_eq!(pg.patches[0].risk_level, RiskLevel::Low);
    }

    #[test]
    fn generates_a_joined_unified_diff() {
        let tmp = tmpdir("patch-joined");
        let mut pg = generator(&tmp);
        pg.add_patch(
            &tmp.join("file1.py"),
            "content1\n",
            "modified1\n",
            "test_fix",
        );
        pg.add_patch(
            &tmp.join("file2.py"),
            "content2\n",
            "modified2\n",
            "test_fix",
        );
        let diff = pg.generate_unified_diff();
        assert_eq!(
            diff,
            "--- a/file1.py\n+++ b/file1.py\n@@ -1 +1 @@\n-content1\n+modified1\n\
             --- a/file2.py\n+++ b/file2.py\n@@ -1 +1 @@\n-content2\n+modified2\n"
        );
    }

    #[test]
    fn summary_counts_risks_and_preserves_fix_type_order() {
        let tmp = tmpdir("patch-summary");
        let mut pg = generator(&tmp);
        pg.add_patch(&tmp.join("README.md"), "aaaa", "bbbb", "docs_regen");
        pg.add_patch(&tmp.join("test_file.py"), "aaaa", "bbbb", "format_fix");
        pg.add_patch(&tmp.join("other.md"), "aaaa", "bbbb", "docs_regen");
        let summary = pg.get_summary();
        assert_eq!(summary.total_files, 3);
        assert_eq!(summary.total_low_risk, 2);
        assert_eq!(summary.total_medium_risk, 1);
        assert_eq!(summary.total_high_risk, 0);
        assert_eq!(
            summary.by_fix_type,
            vec![("docs_regen".to_string(), 2), ("format_fix".to_string(), 1)]
        );
        assert_eq!(summary.requires_approval, 1);
    }

    #[test]
    fn dry_run_writes_nothing() {
        let tmp = tmpdir("patch-dryrun");
        let mut pg = generator(&tmp);
        let file_path = tmp.join("test.py");
        fs::write(&file_path, "original").unwrap();
        pg.add_patch(&file_path, "original", "modified", "test_fix");
        let (summary, diff, patches) = pg.dry_run();
        assert_eq!(summary.total_files, 1);
        assert!(!diff.is_empty());
        assert_eq!(patches.len(), 1);
        assert_eq!(fs::read_to_string(&file_path).unwrap(), "original");
    }

    // ── The approval gate ────────────────────────────────────────────

    #[test]
    fn applies_low_risk_without_approval() {
        let tmp = tmpdir("patch-apply-low");
        let mut pg = generator(&tmp);
        let file_path = tmp.join("README.md");
        fs::write(&file_path, "original").unwrap();
        pg.add_patch(&file_path, "original", "modified", "docs_regen");
        match pg.apply(false) {
            ApplyOutcome::Executed {
                status,
                applied,
                failed,
            } => {
                assert_eq!(status, "success");
                assert_eq!(applied, vec!["README.md".to_string()]);
                assert!(failed.is_empty());
            }
            other => panic!("expected Executed, got {other:?}"),
        }
        assert_eq!(fs::read_to_string(&file_path).unwrap(), "modified");
    }

    #[test]
    fn medium_risk_requires_approval_and_writes_nothing() {
        let tmp = tmpdir("patch-apply-medium");
        let mut pg = generator(&tmp);
        let file_path = tmp.join("routes.py");
        fs::write(&file_path, "original").unwrap();
        pg.add_patch(&file_path, "original", "modified", "format_fix");
        match pg.apply(false) {
            ApplyOutcome::RequiresApproval { message, patches } => {
                assert_eq!(message, "1 patches require approval");
                assert_eq!(patches.len(), 1);
                assert_eq!(patches[0].risk_level, RiskLevel::Medium);
            }
            other => panic!("expected RequiresApproval, got {other:?}"),
        }
        assert_eq!(fs::read_to_string(&file_path).unwrap(), "original");
    }

    #[test]
    fn one_risky_patch_blocks_the_whole_batch() {
        // The gate is global, not per-file: a single medium-risk patch
        // stops the safe ones from being written too.
        let tmp = tmpdir("patch-apply-mixed");
        let mut pg = generator(&tmp);
        let safe_file = tmp.join("README.md");
        let risky_file = tmp.join("routes.py");
        fs::write(&safe_file, "original").unwrap();
        fs::write(&risky_file, "original").unwrap();
        pg.add_patch(&safe_file, "original", "modified", "docs_regen");
        pg.add_patch(&risky_file, "original", "modified", "format_fix");
        assert!(matches!(
            pg.apply(false),
            ApplyOutcome::RequiresApproval { .. }
        ));
        assert_eq!(fs::read_to_string(&safe_file).unwrap(), "original");
        assert_eq!(fs::read_to_string(&risky_file).unwrap(), "original");
    }

    #[test]
    fn skip_approval_applies_everything() {
        let tmp = tmpdir("patch-skip-approval");
        let mut pg = generator(&tmp);
        let file_path = tmp.join("routes.py");
        fs::write(&file_path, "original").unwrap();
        pg.add_patch(&file_path, "original", "modified", "format_fix");
        match pg.apply(true) {
            ApplyOutcome::Executed {
                status, applied, ..
            } => {
                assert_eq!(status, "success");
                assert_eq!(applied.len(), 1);
            }
            other => panic!("expected Executed, got {other:?}"),
        }
        assert_eq!(fs::read_to_string(&file_path).unwrap(), "modified");
    }

    #[test]
    fn per_file_failure_yields_partial_not_abort() {
        // Python applies in list order with per-file tolerance; the
        // "improvement" of aborting on first failure would change
        // observable behavior, so partial is preserved.
        let tmp = tmpdir("patch-partial");
        let mut pg = generator(&tmp);
        let good = tmp.join("README.md");
        fs::write(&good, "original").unwrap();
        pg.add_patch(&good, "original", "modified", "docs_regen");
        // A path whose parent does not exist: write fails, the run
        // continues.
        pg.add_patch(
            &tmp.join("missing-dir/other.md"),
            "original",
            "modified",
            "docs_regen",
        );
        match pg.apply(true) {
            ApplyOutcome::Executed {
                status,
                applied,
                failed,
            } => {
                assert_eq!(status, "partial");
                assert_eq!(applied, vec!["README.md".to_string()]);
                assert_eq!(failed, vec!["missing-dir/other.md".to_string()]);
            }
            other => panic!("expected Executed, got {other:?}"),
        }
        assert_eq!(fs::read_to_string(&good).unwrap(), "modified");
    }

    #[test]
    fn empty_generator_applies_successfully() {
        let tmp = tmpdir("patch-empty");
        let pg = generator(&tmp);
        assert!(matches!(
            pg.apply(false),
            ApplyOutcome::Executed {
                status: "success",
                ..
            }
        ));
    }

    // ── Ancillary surfaces ───────────────────────────────────────────

    #[test]
    fn commit_message_matches_python_layout() {
        let tmp = tmpdir("patch-commitmsg");
        let mut pg = generator(&tmp);
        pg.add_patch(&tmp.join("file1.md"), "aaaa", "bbbb", "docs_regen");
        pg.add_patch(&tmp.join("file2.py"), "aaaa", "bbbb", "format_fix");
        assert_eq!(
            pg.create_commit_message(),
            "fix: apply autofixes\n\n\
             - docs_regen: 1 files\n\
             - format_fix: 1 files\n\n\
             Total files modified: 2\n\
             Risk levels: 2 low, 0 medium, 0 high\n\n\
             Generated with Aethyme Autofixer"
        );
    }

    #[test]
    fn save_patch_file_and_changed_files() {
        let tmp = tmpdir("patch-save");
        let mut pg = generator(&tmp);
        let file_path = tmp.join("test.py");
        fs::write(&file_path, "original").unwrap();
        pg.add_patch(&file_path, "original", "modified", "test_fix");
        let output = tmp.join("changes.patch");
        assert_eq!(pg.save_patch_file(&output).unwrap(), output);
        assert!(!fs::read_to_string(&output).unwrap().is_empty());
        assert_eq!(pg.get_changed_files(), vec![tmp.join("test.py")]);
    }

    #[test]
    fn relative_to_is_lexical() {
        assert_eq!(
            relative_to(Path::new("/a/b/c"), Path::new("/a/b")),
            Some(PathBuf::from("c"))
        );
        assert_eq!(
            relative_to(Path::new("/a/b"), Path::new("/a/b")),
            Some(PathBuf::from("."))
        );
        assert_eq!(relative_to(Path::new("/x/y"), Path::new("/a/b")), None);
    }

    #[test]
    fn mode_names_are_stable() {
        assert_eq!(
            [PatchMode::DryRun, PatchMode::Apply, PatchMode::Pr].map(PatchMode::as_str),
            ["dry_run", "apply", "pr"]
        );
    }

    #[test]
    fn a_target_that_cannot_be_read_is_not_overwritten() {
        let tmp = tmpdir("patch-unreadable");
        fs::create_dir_all(tmp.join("docs.md")).unwrap();
        let patch = FilePatch::new(
            PathBuf::from("docs.md"),
            "a\n".into(),
            "b\n".into(),
            "link_fix".into(),
            RiskLevel::Low,
        );
        assert!(!patch.apply(Some(&tmp)));
        assert!(tmp.join("docs.md").is_dir());
    }

    #[test]
    fn absolute_paths_inside_the_repository_are_stored_relative() {
        let tmp = tmpdir("patch-absolute");
        fs::write(tmp.join("a.md"), "one\n").unwrap();
        let mut patches = generator(&tmp);
        let index = patches
            .add_patch(&tmp.join("a.md"), "one\n", "two\n", "link_fix")
            .unwrap();
        assert_eq!(patches.patches[index].file_path, PathBuf::from("a.md"));
    }

    // ── Containment ──────────────────────────────────────────────────

    #[cfg(unix)]
    fn rewrite(file_path: PathBuf, original: &str) -> FilePatch {
        FilePatch::new(
            file_path,
            original.to_string(),
            "new".to_string(),
            "test_fix".to_string(),
            RiskLevel::Low,
        )
    }

    /// A repository and a sibling directory holding `keep.txt`.
    #[cfg(unix)]
    fn repo_and_outside(tag: &str) -> (PathBuf, PathBuf) {
        let tmp = tmpdir(tag);
        let (repo, outside) = (tmp.join("repo"), tmp.join("outside"));
        fs::create_dir(&repo).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("keep.txt"), "old").unwrap();
        (repo, outside)
    }

    #[cfg(unix)]
    fn kept(outside: &Path) -> String {
        fs::read_to_string(outside.join("keep.txt")).unwrap()
    }

    #[test]
    #[cfg(unix)]
    fn apply_refuses_a_symlinked_target() {
        let (repo, outside) = repo_and_outside("patch-link-file");
        std::os::unix::fs::symlink(outside.join("keep.txt"), repo.join("link.txt")).unwrap();
        let patch = rewrite(PathBuf::from("link.txt"), "old");
        assert!(!patch.apply(Some(&repo)));
        assert!(!rewrite(repo.join("link.txt"), "old").apply(None));
        assert_eq!(kept(&outside), "old");
    }

    #[test]
    #[cfg(unix)]
    fn apply_refuses_a_symlinked_parent_leaving_the_repository() {
        let (repo, outside) = repo_and_outside("patch-link-parent");
        std::os::unix::fs::symlink(&outside, repo.join("sub")).unwrap();
        assert!(!rewrite(PathBuf::from("sub/keep.txt"), "old").apply(Some(&repo)));
        assert!(!rewrite(PathBuf::from("sub/created.txt"), "").apply(Some(&repo)));
        assert_eq!(kept(&outside), "old");
        assert!(!outside.join("created.txt").exists());
    }

    #[test]
    #[cfg(unix)]
    fn apply_refuses_a_parent_component_that_leaves_the_repository() {
        let (repo, outside) = repo_and_outside("patch-dotdot");
        assert!(!rewrite(PathBuf::from("../outside/keep.txt"), "old").apply(Some(&repo)));
        assert!(!rewrite(PathBuf::from(".."), "").apply(Some(&repo)));
        assert_eq!(kept(&outside), "old");
    }

    #[test]
    #[cfg(unix)]
    fn apply_refuses_an_absolute_path_outside_the_root() {
        let (repo, outside) = repo_and_outside("patch-abs-outside");
        assert!(!rewrite(outside.join("keep.txt"), "old").apply(Some(&repo)));
        assert_eq!(kept(&outside), "old");
    }

    #[test]
    #[cfg(unix)]
    fn apply_accepts_in_repository_paths_through_an_aliased_root() {
        let (repo, outside) = repo_and_outside("patch-alias");
        let alias = outside.with_file_name("alias");
        std::os::unix::fs::symlink(&repo, &alias).unwrap();
        fs::write(repo.join("a.txt"), "old").unwrap();
        fs::write(repo.join("b.txt"), "old").unwrap();
        assert!(rewrite(repo.join("a.txt"), "old").apply(Some(&alias)));
        assert!(rewrite(alias.join("b.txt"), "old").apply(Some(&repo)));
        assert_eq!(fs::read_to_string(repo.join("a.txt")).unwrap(), "new");
        assert_eq!(fs::read_to_string(repo.join("b.txt")).unwrap(), "new");
    }

    #[test]
    #[cfg(unix)]
    fn apply_creates_new_files_and_keeps_modes() {
        use std::os::unix::fs::PermissionsExt;
        let (repo, _) = repo_and_outside("patch-create");
        assert!(rewrite(PathBuf::from("created.txt"), "").apply(Some(&repo)));
        assert_eq!(fs::read_to_string(repo.join("created.txt")).unwrap(), "new");
        let script = repo.join("run.sh");
        fs::write(&script, "old").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o750)).unwrap();
        assert!(rewrite(PathBuf::from("run.sh"), "old").apply(Some(&repo)));
        let mode = fs::metadata(&script).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o750);
    }

    #[test]
    #[cfg(unix)]
    fn a_link_that_appears_after_the_check_is_not_opened() {
        let (repo, outside) = repo_and_outside("patch-race");
        let link = repo.join("late.txt");
        std::os::unix::fs::symlink(outside.join("keep.txt"), &link).unwrap();
        assert!(crate::nofollow::read(&link).is_err());
        assert!(crate::nofollow::write(&link, "new").is_err());
        assert_eq!(kept(&outside), "old");
    }
}
