//! Port of `src/autofixers/fixers/format_fixer.py`.
//!
//! This fixer's own logic is tool discovery plus subprocess
//! orchestration — it shells out to black/autopep8/prettier/gofmt/
//! rustfmt and returns whatever they print. The plan's risk item calls
//! out that formatter versions differ per machine, so the committed
//! tests assert on the ORCHESTRATION (which tool, which argv, which
//! stdin, which timeout, and the fallback order) through an injectable
//! runner, rather than on formatted bytes. Byte comparison of the
//! produced patches still happens in the parity corpus, where both
//! implementations shell out to the same installed binaries and so must
//! agree exactly.
//!
//! Note: the Python `__init__` also accepts and stores a `formatter`
//! argument that nothing ever reads. It is not carried over — it has no
//! observable behavior — and the CLI never passed it.

use crate::fix::command::CommandRunner;
#[cfg(test)]
use crate::fix::command::RunOutcome;
use crate::fix::fixers::base::Fixer;
#[cfg(test)]
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

mod availability;
mod construction;
mod edition;
mod tools;
mod workspace;
#[cfg(test)]
use construction::freeze_repo_path;
use edition::{manifest_if_present, read_manifest, rust_edition, supported_rust_edition};
#[cfg(test)]
use tools::prettier_parser;
use tools::{is_tool_available, language_for};
use workspace::inherited_workspace_edition;

/// Per-language tool preference order. `yapf` is listed but has NO
/// dispatch branch in `run_formatter`, so when it is the only Python
/// formatter present `can_fix` says yes and `fix` always returns
/// nothing. Preserved.
const FORMATTERS: [(&str, &[&str]); 5] = [
    ("python", &["black", "autopep8", "yapf"]),
    ("javascript", &["prettier"]),
    ("typescript", &["prettier"]),
    ("go", &["gofmt"]),
    ("rust", &["rustfmt"]),
];

const VERSION_TIMEOUT: Duration = Duration::from_secs(5);
const FORMAT_TIMEOUT: Duration = Duration::from_secs(30);

pub struct FormatFixer {
    repo_path: PathBuf,
    repo_path_prefix: PathBuf,
    runner: Box<dyn CommandRunner>,
    /// `(language, tools)` in `FORMATTERS` order; every language key is
    /// present even when its tool list is empty, matching the Python
    /// dict.
    available_tools: Vec<(&'static str, Vec<&'static str>)>,
}

impl Fixer for FormatFixer {
    fn fix_type(&self) -> &'static str {
        "format_fix"
    }

    fn can_fix(&self, file_path: &Path) -> bool {
        let Some(language) = language_for(file_path) else {
            return false;
        };
        self.tools_for(language)
            .is_some_and(|tools| !tools.is_empty())
    }

    /// Port of `fix`: try each available tool in preference order and
    /// take the first result that is non-empty AND different from the
    /// input. An empty formatter output is treated as "no fix" because
    /// the Python truthiness test rejects the empty string.
    fn fix(&self, file_path: &Path, content: &str) -> Option<String> {
        let language = language_for(file_path)?;
        let tools = self.tools_for(language)?.clone();
        for tool in tools {
            if let Some(formatted) = self.run_formatter(tool, file_path, content)
                && !formatted.is_empty()
                && formatted != content
            {
                return Some(formatted);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Records every invocation and replies from a scripted table, so
    /// the assertions are about orchestration rather than formatter
    /// output.
    /// One recorded runner invocation: argv, working directory, timeout.
    type RecordedCall = (Vec<String>, Option<String>, Option<Duration>);

    #[derive(Default)]
    struct FakeRunner {
        calls: Mutex<Vec<RecordedCall>>,
        available: Vec<&'static str>,
        replies: Mutex<Vec<RunOutcome>>,
        default_reply: Mutex<Option<RunOutcome>>,
    }

    impl FakeRunner {
        fn new(available: Vec<&'static str>) -> Arc<Self> {
            Arc::new(FakeRunner {
                available,
                ..Default::default()
            })
        }

        fn formatting(self: &Arc<Self>, stdout: &str) -> Arc<Self> {
            *self.default_reply.lock().unwrap() = Some(RunOutcome::Completed {
                code: 0,
                stdout: stdout.as_bytes().to_vec(),
            });
            self.clone()
        }

        fn scripted(self: &Arc<Self>, replies: Vec<RunOutcome>) -> Arc<Self> {
            *self.replies.lock().unwrap() = replies;
            self.clone()
        }

        /// Every non-`--version` invocation, argv only.
        fn format_calls(&self) -> Vec<Vec<String>> {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .filter(|(argv, _, _)| argv.get(1).map(String::as_str) != Some("--version"))
                .map(|(argv, _, _)| argv.clone())
                .collect()
        }

        fn version_calls(&self) -> Vec<(Vec<String>, Option<String>, Option<Duration>)> {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .filter(|(argv, _, _)| argv.get(1).map(String::as_str) == Some("--version"))
                .cloned()
                .collect()
        }
    }

    impl CommandRunner for FakeRunner {
        fn run(
            &self,
            argv: &[&str],
            stdin: Option<&[u8]>,
            timeout: Option<Duration>,
            _cwd: Option<&Path>,
        ) -> RunOutcome {
            self.calls.lock().unwrap().push((
                argv.iter().map(|s| s.to_string()).collect(),
                stdin.map(|b| String::from_utf8_lossy(b).to_string()),
                timeout,
            ));
            if argv.get(1) == Some(&"--version") {
                return if self.available.contains(&argv[0]) {
                    RunOutcome::Completed {
                        code: 0,
                        stdout: b"1.0\n".to_vec(),
                    }
                } else {
                    RunOutcome::Failed
                };
            }
            let mut scripted = self.replies.lock().unwrap();
            if !scripted.is_empty() {
                return scripted.remove(0);
            }
            self.default_reply
                .lock()
                .unwrap()
                .clone()
                .unwrap_or(RunOutcome::Failed)
        }
    }

    /// Adapter so a shared fake can be both injected and inspected.
    struct SharedRunner(Arc<FakeRunner>);

    impl CommandRunner for SharedRunner {
        fn run(
            &self,
            argv: &[&str],
            stdin: Option<&[u8]>,
            timeout: Option<Duration>,
            cwd: Option<&Path>,
        ) -> RunOutcome {
            self.0.run(argv, stdin, timeout, cwd)
        }
    }

    fn discovered(fake: &Arc<FakeRunner>) -> FormatFixer {
        FormatFixer::with_runner(Box::new(SharedRunner(fake.clone())))
    }

    /// A fixer with a pre-set tool table, skipping discovery so the
    /// recorded calls are only the formatting ones.
    fn preloaded(
        tools: Vec<(&'static str, Vec<&'static str>)>,
        fake: &Arc<FakeRunner>,
    ) -> FormatFixer {
        let repo_path = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        FormatFixer {
            repo_path: freeze_repo_path(&repo_path),
            repo_path_prefix: repo_path,
            runner: Box::new(SharedRunner(fake.clone())),
            available_tools: tools,
        }
    }

    struct TempRepo(PathBuf);

    impl TempRepo {
        fn new() -> Self {
            use std::sync::atomic::{AtomicUsize, Ordering};

            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "aethyme-format-edition-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            TempRepo(path)
        }

        fn write(&self, relative: &str, contents: &str) -> PathBuf {
            let path = self.0.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, contents).unwrap();
            path
        }
    }

    impl Drop for TempRepo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn rust_fixer(repo: &TempRepo, fake: &Arc<FakeRunner>) -> FormatFixer {
        preloaded_at(&repo.0, vec![("rust", vec!["rustfmt"])], fake)
    }

    fn preloaded_at(
        repo_path: &Path,
        tools: Vec<(&'static str, Vec<&'static str>)>,
        fake: &Arc<FakeRunner>,
    ) -> FormatFixer {
        FormatFixer {
            repo_path: freeze_repo_path(repo_path),
            repo_path_prefix: repo_path.to_path_buf(),
            runner: Box::new(SharedRunner(fake.clone())),
            available_tools: tools,
        }
    }

    fn assert_rustfmt_edition(fake: &FakeRunner, edition: &str) {
        assert_eq!(
            fake.format_calls(),
            vec![vec![
                "rustfmt".to_string(),
                "--edition".to_string(),
                edition.to_string(),
                "--emit".to_string(),
                "stdout".to_string(),
            ]]
        );
    }

    // ── Discovery ────────────────────────────────────────────────────

    #[test]
    fn discovery_probes_every_language_tool_pair() {
        let fake = FakeRunner::new(vec![]);
        let fixer = discovered(&fake);
        let probes: Vec<Vec<String>> = fake.version_calls().into_iter().map(|c| c.0).collect();
        assert_eq!(
            probes,
            vec![
                vec!["black", "--version"],
                vec!["autopep8", "--version"],
                vec!["yapf", "--version"],
                vec!["prettier", "--version"],
                vec!["prettier", "--version"],
                vec!["gofmt", "--version"],
                vec!["rustfmt", "--version"],
            ],
            "prettier is probed once per language, exactly as in Python"
        );
        // Every language key is present even with no tools found.
        assert_eq!(
            fixer
                .get_formatter_info()
                .iter()
                .map(|(l, _)| *l)
                .collect::<Vec<_>>(),
            vec!["python", "javascript", "typescript", "go", "rust"]
        );
        assert!(fixer.get_formatter_info().iter().all(|(_, t)| t.is_empty()));
    }

    #[test]
    fn version_probes_carry_no_stdin_and_a_five_second_timeout() {
        let fake = FakeRunner::new(vec!["black"]);
        discovered(&fake);
        for (argv, stdin, timeout) in fake.version_calls() {
            assert!(stdin.is_none(), "{argv:?} must not receive stdin");
            assert_eq!(timeout, Some(Duration::from_secs(5)), "{argv:?}");
        }
    }

    #[test]
    fn discovery_keeps_only_tools_that_exit_zero() {
        let fake = FakeRunner::new(vec!["black", "yapf", "rustfmt"]);
        let fixer = discovered(&fake);
        assert_eq!(
            fixer.get_formatter_info(),
            vec![
                ("python", vec!["black", "yapf"]),
                ("javascript", vec![]),
                ("typescript", vec![]),
                ("go", vec![]),
                ("rust", vec!["rustfmt"]),
            ]
        );
    }

    #[test]
    fn can_fix_requires_an_available_tool_for_the_language() {
        let fixer = discovered(&FakeRunner::new(vec!["black"]));
        assert!(fixer.can_fix(Path::new("a.py")));
        for name in ["a.js", "a.go", "a.md", "a"] {
            assert!(!fixer.can_fix(Path::new(name)), "{name}");
        }
        let fixer = discovered(&FakeRunner::new(vec!["prettier"]));
        for name in ["a.js", "a.jsx", "a.ts", "a.tsx"] {
            assert!(fixer.can_fix(Path::new(name)), "{name}");
        }
        assert!(!fixer.can_fix(Path::new("a.py")));
    }

    // ── Orchestration ────────────────────────────────────────────────

    #[test]
    fn each_tool_gets_its_python_argv_and_the_content_on_stdin() {
        for (language, tool, file, expected) in [
            ("python", "black", "a.py", vec!["black", "--quiet", "-"]),
            ("python", "autopep8", "a.py", vec!["autopep8", "-"]),
            (
                "javascript",
                "prettier",
                "a.js",
                vec!["prettier", "--parser", "babel"],
            ),
            (
                "javascript",
                "prettier",
                "a.jsx",
                vec!["prettier", "--parser", "babel"],
            ),
            (
                "typescript",
                "prettier",
                "a.ts",
                vec!["prettier", "--parser", "typescript"],
            ),
            (
                "typescript",
                "prettier",
                "a.tsx",
                vec!["prettier", "--parser", "typescript"],
            ),
            ("go", "gofmt", "a.go", vec!["gofmt"]),
            (
                "rust",
                "rustfmt",
                "a.rs",
                vec!["rustfmt", "--edition", "2015", "--emit", "stdout"],
            ),
        ] {
            let repo = TempRepo::new();
            let file_path = repo.write(file, "in\n");
            let fake = FakeRunner::new(vec![]).formatting("out\n");
            let fixer = preloaded_at(&repo.0, vec![(language, vec![tool])], &fake);
            assert_eq!(
                fixer.fix(&file_path, "in\n"),
                Some("out\n".to_string()),
                "{tool} on {file}"
            );
            assert_eq!(fake.format_calls(), vec![expected], "{tool} on {file}");
            let recorded = fake.calls.lock().unwrap();
            assert_eq!(recorded[0].1.as_deref(), Some("in\n"), "{tool} stdin");
            assert_eq!(
                recorded[0].2,
                Some(Duration::from_secs(30)),
                "{tool} timeout"
            );
        }
    }

    #[test]
    fn rustfmt_uses_the_nearest_package_manifest_edition() {
        let repo = TempRepo::new();
        repo.write(
            "Cargo.toml",
            "[workspace]\nmembers = [\"crates/member\"]\n[workspace.package]\nedition = \"2018\"\n",
        );
        repo.write(
            "crates/member/Cargo.toml",
            "[package]\nname = \"member\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        );
        let file = repo.write("crates/member/src/lib.rs", "fn f() {}\n");
        let fake = FakeRunner::new(vec![]).formatting("formatted\n");
        let fixer = rust_fixer(&repo, &fake);

        assert_eq!(fixer.fix(&file, "input\n"), Some("formatted\n".to_string()));
        assert_rustfmt_edition(&fake, "2024");
    }

    #[test]
    fn repo_root_constructor_passes_the_supplied_root_to_rustfmt() {
        let repo = TempRepo::new();
        repo.write(
            "Cargo.toml",
            "[package]\nname = \"member\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        );
        repo.write("src/lib.rs", "fn f() {}\n");
        let fake = FakeRunner::new(vec!["rustfmt"]).formatting("formatted\n");
        let fixer =
            FormatFixer::with_repo_path_and_runner(&repo.0, Box::new(SharedRunner(fake.clone())));

        assert_eq!(
            fixer.fix(Path::new("src/lib.rs"), "input\n"),
            Some("formatted\n".to_string())
        );
        assert_rustfmt_edition(&fake, "2024");
    }

    #[test]
    fn rustfmt_inherits_edition_from_the_nearest_workspace() {
        let repo = TempRepo::new();
        repo.write(
            "Cargo.toml",
            "[workspace]\nmembers = [\"crates/member\"]\n[workspace.package]\nedition = \"2024\"\n",
        );
        repo.write(
            "crates/member/Cargo.toml",
            "[package]\nname = \"member\"\nversion = \"0.1.0\"\nedition.workspace = true\n",
        );
        repo.write("crates/member/src/lib.rs", "fn f() {}\n");
        let fake = FakeRunner::new(vec![]).formatting("formatted\n");
        let fixer = rust_fixer(&repo, &fake);

        assert_eq!(
            fixer.fix(Path::new("crates/member/src/lib.rs"), "input\n"),
            Some("formatted\n".to_string())
        );
        assert_rustfmt_edition(&fake, "2024");
    }

    #[test]
    fn rustfmt_prefers_a_package_explicit_workspace_path() {
        let repo = TempRepo::new();
        repo.write(
            "Cargo.toml",
            "[workspace]\nmembers = []\n[workspace.package]\nedition = \"2018\"\n",
        );
        repo.write(
            "workspace-b/Cargo.toml",
            "[workspace]\nmembers = [\"../members/crate\"]\n[workspace.package]\nedition = \"2024\"\n",
        );
        repo.write(
            "members/crate/Cargo.toml",
            "[package]\nname = \"member\"\nversion = \"0.1.0\"\nworkspace = \"../../workspace-b\"\nedition.workspace = true\n",
        );
        let file = repo.write("members/crate/src/lib.rs", "fn f() {}\n");
        let fake = FakeRunner::new(vec![]).formatting("formatted\n");
        let fixer = rust_fixer(&repo, &fake);

        assert_eq!(fixer.fix(&file, "input\n"), Some("formatted\n".to_string()));
        assert_rustfmt_edition(&fake, "2024");
    }

    #[test]
    fn rustfmt_uses_the_cargo_default_when_package_omits_edition() {
        let repo = TempRepo::new();
        repo.write(
            "Cargo.toml",
            "[package]\nname = \"legacy\"\nversion = \"0.1.0\"\n",
        );
        let file = repo.write("src/lib.rs", "fn f() {}\n");
        let fake = FakeRunner::new(vec![]).formatting("formatted\n");
        let fixer = rust_fixer(&repo, &fake);

        assert_eq!(fixer.fix(&file, "input\n"), Some("formatted\n".to_string()));
        assert_rustfmt_edition(&fake, "2015");
    }

    #[test]
    fn rustfmt_declines_malformed_or_unknown_manifest_editions() {
        let repo = TempRepo::new();
        repo.write(
            "Cargo.toml",
            "[workspace]\nmembers = [\"crates/malformed\", \"crates/nonstring\", \"crates/unknown\"]\n[workspace.package]\nedition = \"2024\"\n",
        );
        repo.write(
            "crates/malformed/Cargo.toml",
            "[package\nedition = \"2024\"\n",
        );
        repo.write(
            "crates/nonstring/Cargo.toml",
            "[package]\nname = \"nonstring\"\nversion = \"0.1.0\"\nedition = 2024\n",
        );
        repo.write(
            "crates/unknown/Cargo.toml",
            "[package]\nname = \"unknown\"\nversion = \"0.1.0\"\nedition = \"2030\"\n",
        );
        let malformed = repo.write("crates/malformed/src/lib.rs", "fn f() {}\n");
        let nonstring = repo.write("crates/nonstring/src/lib.rs", "fn f() {}\n");
        let unknown = repo.write("crates/unknown/src/lib.rs", "fn f() {}\n");
        let fake = FakeRunner::new(vec![]).formatting("formatted\n");
        let fixer = rust_fixer(&repo, &fake);

        assert_eq!(fixer.fix(&malformed, "input\n"), None);
        assert_eq!(fixer.fix(&nonstring, "input\n"), None);
        assert_eq!(fixer.fix(&unknown, "input\n"), None);
        assert!(fake.format_calls().is_empty());
    }

    #[test]
    fn rustfmt_declines_unresolved_workspace_inheritance() {
        let repo = TempRepo::new();
        repo.write("Cargo.toml", "[workspace]\nmembers = [\"crates/member\"]\n");
        repo.write(
            "crates/member/Cargo.toml",
            "[package]\nname = \"member\"\nversion = \"0.1.0\"\nedition.workspace = true\n",
        );
        let file = repo.write("crates/member/src/lib.rs", "fn f() {}\n");
        let fake = FakeRunner::new(vec![]).formatting("formatted\n");
        let fixer = rust_fixer(&repo, &fake);

        assert_eq!(fixer.fix(&file, "input\n"), None);
        assert!(fake.format_calls().is_empty());
    }

    #[test]
    fn rustfmt_declines_inheritance_without_a_discoverable_workspace() {
        let repo = TempRepo::new();
        repo.write(
            "Cargo.toml",
            "[package]\nname = \"parent\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        );
        repo.write(
            "nested/Cargo.toml",
            "[package]\nname = \"member\"\nversion = \"0.1.0\"\nedition.workspace = true\n",
        );
        let file = repo.write("nested/src/lib.rs", "fn f() {}\n");
        let fake = FakeRunner::new(vec![]).formatting("formatted\n");
        let fixer = rust_fixer(&repo, &fake);

        assert_eq!(fixer.fix(&file, "input\n"), None);
        assert!(fake.format_calls().is_empty());
    }

    #[test]
    fn rustfmt_declines_a_virtual_workspace_without_an_owning_package() {
        let repo = TempRepo::new();
        repo.write("Cargo.toml", "[workspace]\nmembers = []\n");
        let file = repo.write("src/lib.rs", "fn f() {}\n");
        let fake = FakeRunner::new(vec![]).formatting("formatted\n");
        let fixer = rust_fixer(&repo, &fake);

        assert_eq!(fixer.fix(&file, "input\n"), None);
        assert!(fake.format_calls().is_empty());
    }

    #[test]
    fn rustfmt_declines_nested_virtual_or_invalid_package_manifests() {
        let repo = TempRepo::new();
        repo.write(
            "Cargo.toml",
            "[package]\nname = \"outer\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        );
        repo.write("nested-virtual/Cargo.toml", "[workspace]\nmembers = []\n");
        repo.write(
            "nested-wrong-type/Cargo.toml",
            "package = \"not a table\"\n",
        );
        let virtual_file = repo.write("nested-virtual/src/lib.rs", "fn f() {}\n");
        let wrong_type_file = repo.write("nested-wrong-type/src/lib.rs", "fn f() {}\n");
        let fake = FakeRunner::new(vec![]).formatting("formatted\n");
        let fixer = rust_fixer(&repo, &fake);

        assert_eq!(fixer.fix(&virtual_file, "input\n"), None);
        assert_eq!(fixer.fix(&wrong_type_file, "input\n"), None);
        assert!(fake.format_calls().is_empty());
    }

    #[test]
    fn rustfmt_declines_a_present_but_unreadable_manifest() {
        let repo = TempRepo::new();
        fs::create_dir_all(repo.0.join("Cargo.toml")).unwrap();
        let file = repo.write("src/lib.rs", "fn f() {}\n");
        let fake = FakeRunner::new(vec![]).formatting("formatted\n");
        let fixer = rust_fixer(&repo, &fake);

        assert_eq!(fixer.fix(&file, "input\n"), None);
        assert!(fake.format_calls().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn rustfmt_resolves_symlinks_before_parent_components() {
        let repo = TempRepo::new();
        let outside = TempRepo::new();
        repo.write(
            "Cargo.toml",
            "[package]\nname = \"inside\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        );
        repo.write("src/lib.rs", "fn f() {}\n");
        fs::create_dir_all(outside.0.join("nested")).unwrap();
        let outside_file = outside.write("src/lib.rs", "fn f() {}\n");
        std::os::unix::fs::symlink(outside.0.join("nested"), repo.0.join("alias")).unwrap();
        let path_with_symlink_and_parent = repo.0.join("alias/../src/lib.rs");
        let fake = FakeRunner::new(vec![]).formatting("formatted\n");
        let fixer = rust_fixer(&repo, &fake);

        assert_eq!(
            fs::canonicalize(&path_with_symlink_and_parent).unwrap(),
            fs::canonicalize(&outside_file).unwrap()
        );
        assert_eq!(fixer.fix(&path_with_symlink_and_parent, "input\n"), None);
        assert!(fake.format_calls().is_empty());
    }

    #[test]
    fn rustfmt_declines_a_file_that_resolves_outside_the_repository() {
        let repo = TempRepo::new();
        let outside = TempRepo::new();
        repo.write(
            "Cargo.toml",
            "[package]\nname = \"inside\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        );
        let file = outside.write("src/lib.rs", "fn f() {}\n");
        let fake = FakeRunner::new(vec![]).formatting("formatted\n");
        let fixer = rust_fixer(&repo, &fake);

        assert_eq!(fixer.fix(&file, "input\n"), None);
        assert!(fake.format_calls().is_empty());
    }

    #[test]
    fn yapf_has_no_dispatch_branch() {
        let fake = FakeRunner::new(vec![]).formatting("out\n");
        let fixer = preloaded(vec![("python", vec!["yapf"])], &fake);
        // can_fix says yes (a tool is "available") but nothing runs.
        assert!(fixer.can_fix(Path::new("a.py")));
        assert_eq!(fixer.fix(Path::new("a.py"), "in\n"), None);
        assert!(fake.format_calls().is_empty());
    }

    #[test]
    fn tools_are_tried_in_order_until_one_changes_the_content() {
        let fake = FakeRunner::new(vec![]).scripted(vec![
            RunOutcome::Failed, // black errors out
            RunOutcome::Completed {
                code: 0,
                stdout: b"fixed\n".to_vec(),
            },
        ]);
        let fixer = preloaded(vec![("python", vec!["black", "autopep8"])], &fake);
        assert_eq!(
            fixer.fix(Path::new("a.py"), "in\n"),
            Some("fixed\n".to_string())
        );
        assert_eq!(
            fake.format_calls(),
            vec![vec!["black", "--quiet", "-"], vec!["autopep8", "-"]]
        );
    }

    #[test]
    fn the_first_changing_tool_wins_and_later_tools_never_run() {
        let fake = FakeRunner::new(vec![]).formatting("fixed\n");
        let fixer = preloaded(vec![("python", vec!["black", "autopep8"])], &fake);
        assert_eq!(
            fixer.fix(Path::new("a.py"), "in\n"),
            Some("fixed\n".to_string())
        );
        assert_eq!(fake.format_calls(), vec![vec!["black", "--quiet", "-"]]);
    }

    #[test]
    fn nonzero_exit_identical_and_empty_output_all_count_as_no_fix() {
        let fake = FakeRunner::new(vec![]).scripted(vec![
            RunOutcome::Completed {
                code: 1,
                stdout: b"ignored\n".to_vec(),
            },
            RunOutcome::Completed {
                code: 0,
                stdout: b"in\n".to_vec(), // identical to the input
            },
        ]);
        let fixer = preloaded(vec![("python", vec!["black", "autopep8", "yapf"])], &fake);
        assert_eq!(fixer.fix(Path::new("a.py"), "in\n"), None);
        assert_eq!(fake.format_calls().len(), 2, "yapf has no branch to call");

        // Empty output is falsy in Python, so it is not a fix either.
        let fake = FakeRunner::new(vec![]).formatting("");
        let fixer = preloaded(vec![("python", vec!["black"])], &fake);
        assert_eq!(fixer.fix(Path::new("a.py"), "in\n"), None);
    }

    #[test]
    fn non_utf8_formatter_output_is_discarded() {
        let fake = FakeRunner::new(vec![]).scripted(vec![RunOutcome::Completed {
            code: 0,
            stdout: vec![0xff, 0xfe],
        }]);
        let fixer = preloaded(vec![("python", vec!["black"])], &fake);
        assert_eq!(fixer.fix(Path::new("a.py"), "in\n"), None);
    }

    #[test]
    fn unknown_language_never_runs_a_tool() {
        let fake = FakeRunner::new(vec![]).formatting("out\n");
        let fixer = preloaded(vec![("python", vec!["black"])], &fake);
        assert_eq!(fixer.fix(Path::new("a.md"), "in\n"), None);
        assert_eq!(fixer.fix(Path::new("a.go"), "in\n"), None);
        assert!(fake.format_calls().is_empty());
    }

    #[test]
    fn prettier_parser_map_uses_the_verbatim_suffix() {
        assert_eq!(prettier_parser(Path::new("a.ts")), "typescript");
        assert_eq!(prettier_parser(Path::new("a.tsx")), "typescript");
        assert_eq!(prettier_parser(Path::new("a.js")), "babel");
        assert_eq!(prettier_parser(Path::new("a.json")), "json");
        assert_eq!(prettier_parser(Path::new("a.css")), "css");
        assert_eq!(prettier_parser(Path::new("a.md")), "markdown");
        // Uppercase is NOT mapped — the Python keys on `suffix` as-is.
        assert_eq!(prettier_parser(Path::new("a.TS")), "babel");
        assert_eq!(prettier_parser(Path::new("a.unknown")), "babel");
    }

    fn manifest(root: &std::path::Path, relative: &str, content: &str) {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn edition_of(repo: &std::path::Path, file: &str) -> Option<String> {
        manifest(repo, file, "fn main() {}\n");
        rust_edition(repo, repo, &repo.join(file))
    }

    #[test]
    fn edition_inheritance_follows_only_well_formed_workspace_keys() {
        let tmp = crate::testsupport::tmpdir("format-workspace-keys");
        let inherit = "[package]\nname = 'm'\nedition.workspace = true\n";
        manifest(
            &tmp,
            "root/Cargo.toml",
            "[workspace.package]\nedition = '2021'\n",
        );
        let absolute = format!("{inherit}workspace = '{}'\n", tmp.join("root").display());
        manifest(&tmp, "absolute/Cargo.toml", &absolute);
        assert_eq!(edition_of(&tmp, "absolute/lib.rs").as_deref(), Some("2021"));

        manifest(
            &tmp,
            "number/Cargo.toml",
            &format!("{inherit}workspace = 3\n"),
        );
        assert_eq!(edition_of(&tmp, "number/lib.rs"), None);

        // A package that names itself as its workspace root has none to read.
        manifest(
            &tmp,
            "own/Cargo.toml",
            &format!("{inherit}workspace = '.'\n"),
        );
        assert_eq!(edition_of(&tmp, "own/lib.rs"), None);
    }

    #[cfg(unix)]
    #[test]
    fn manifests_outside_the_repository_or_unreadable_are_refused() {
        let tmp = crate::testsupport::tmpdir("format-manifest-escape");
        let repo = tmp.join("repo");
        manifest(&tmp, "outside.toml", "[package]\nedition = '2021'\n");
        std::fs::create_dir_all(repo.join("linked")).unwrap();
        std::os::unix::fs::symlink(tmp.join("outside.toml"), repo.join("linked/Cargo.toml"))
            .unwrap();
        assert_eq!(edition_of(&repo, "linked/lib.rs"), None);

        // `<dir>/a.rs` fits in PATH_MAX while `<dir>/Cargo.toml` does not, so
        // looking for the manifest fails with something other than "absent".
        let limit = libc::PATH_MAX as usize;
        let mut deep = std::fs::canonicalize(&repo).unwrap();
        while deep.as_os_str().len() + 101 < limit - 8 {
            deep.push("d".repeat(100));
        }
        let pad = (limit - 8).saturating_sub(deep.as_os_str().len() + 1);
        deep.push("e".repeat(pad.max(1)));
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("a.rs"), "fn main() {}\n").unwrap();
        assert_eq!(rust_edition(&repo, &repo, &deep.join("a.rs")), None);
    }

    #[test]
    fn a_relative_root_survives_a_removed_working_directory() {
        let doomed = crate::testsupport::tmpdir("format-no-cwd");
        crate::testsupport::in_child(
            concat!(
                module_path!(),
                "::a_relative_root_survives_a_removed_working_directory"
            ),
            |command| {
                command.current_dir(&doomed);
            },
            "",
            || {
                std::fs::remove_dir(std::env::current_dir().unwrap()).unwrap();
                assert_eq!(
                    freeze_repo_path(std::path::Path::new("sub")),
                    std::path::PathBuf::from("sub")
                );
            },
        );
    }
}
