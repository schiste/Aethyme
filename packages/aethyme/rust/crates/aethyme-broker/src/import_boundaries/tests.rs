use super::*;

mod languages;
use crate::main_graph::{CatFile, snapshot};
use aethyme_graph_indexer::import_map::{BuildOptions, build_import_map};
use aethyme_graph_storage::main_graph::{
    MAIN_GRAPH_SCHEMA_VERSION, MainGraphMeta, publish_generation,
};

fn git(root: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(root)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

struct Fixture {
    repo: tempfile::TempDir,
    graph: tempfile::TempDir,
}

impl Fixture {
    /// `main` holds one pre-existing forbidden import, `frontend/old.ts`.
    fn new() -> Self {
        Self::with(&[])
    }

    /// [`Self::new`], plus `extra` files on `main` before its map is built.
    fn with(extra: &[(&str, &str)]) -> Self {
        let fixture = Self {
            repo: tempfile::tempdir().unwrap(),
            graph: tempfile::tempdir().unwrap(),
        };
        git(&fixture.root(), &["init", "-q", "-b", "main"]);
        fixture.write("backend/api.ts", "export const api = 1;\n");
        fixture.write("backend/index.ts", "export * from './api';\n");
        fixture.write("shared/util.ts", "export const util = 1;\n");
        fixture.write(
            "frontend/old.ts",
            "import { api } from '../backend/api';\nexport const old = api;\n",
        );
        fixture.write(
            "frontend/ok.ts",
            "import { util } from '../shared/util';\nexport const ok = util;\n",
        );
        fixture.write(
            "backend/server.ts",
            "import { ok } from '../frontend/ok';\nexport const server = ok;\n",
        );
        for (path, content) in extra {
            fixture.write(path, content);
        }
        fixture.publish_main("main");
        fixture
    }

    /// Move `main` and `origin/main` on with `files`, without rebuilding the
    /// map: the map now trails the default branch.
    fn advance_main_without_map(&self, files: &[(String, String)]) -> String {
        git(&self.root(), &["checkout", "-q", "main"]);
        for (path, content) in files {
            self.write(path, content);
        }
        let head = self.commit("main moved on");
        git(
            &self.root(),
            &["update-ref", "refs/remotes/origin/main", &head],
        );
        head
    }

    /// A branch named `name` off `start` with `files` written; its head.
    fn branch_from(&self, start: &str, name: &str, files: &[(&str, &str)]) -> String {
        git(&self.root(), &["checkout", "-q", "-b", name, start]);
        for (path, content) in files {
            self.write(path, content);
        }
        self.commit(name)
    }

    fn root(&self) -> PathBuf {
        std::fs::canonicalize(self.repo.path()).unwrap()
    }

    fn write(&self, path: &str, content: &str) {
        let full = self.root().join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, content).unwrap();
    }

    fn commit(&self, message: &str) -> String {
        git(&self.root(), &["add", "-A"]);
        git(&self.root(), &["commit", "-q", "-m", message]);
        git(&self.root(), &["rev-parse", "HEAD"])
    }

    /// Commit, move the tracking ref there, and publish its map.
    fn publish_main(&self, message: &str) {
        let head = self.commit(message);
        git(
            &self.root(),
            &["update-ref", "refs/remotes/origin/main", &head],
        );
        git(
            &self.root(),
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        let tree = snapshot(&self.root(), &head).unwrap();
        let mut reader = CatFile::spawn(&self.root()).unwrap();
        let (map, stats) =
            build_import_map(tree, None, &BuildOptions::default(), &mut reader).unwrap();
        let meta = MainGraphMeta {
            schema: MAIN_GRAPH_SCHEMA_VERSION,
            commit: head,
            tracking_ref: "origin/main".into(),
            built_at_ms: 1,
            engine_version: "test".into(),
            files: stats.files,
            parsed_files: stats.parsed_files,
            edges: stats.edges,
            unresolved_local: stats.unresolved_local,
            incremental: false,
            base_commit: None,
            files_reparsed: stats.files_reparsed,
            incremental_chain: 0,
            last_full_build_ms: 1,
            phases_ms: Default::default(),
            coverage: Default::default(),
        };
        publish_generation(self.graph.path(), &meta, &map).unwrap();
    }

    /// A branch off `main` with `files` written; its head.
    fn branch(&self, files: &[(&str, &str)]) -> String {
        git(&self.root(), &["checkout", "-q", "-b", "change", "main"]);
        for (path, content) in files {
            self.write(path, content);
        }
        self.commit("change")
    }

    fn check(&self, head: &str, level: BoundaryLevel) -> ImportBoundaryFinding {
        check_new_imports(
            &self.root(),
            "origin/main",
            head,
            &policy(level),
            Some(self.graph.path().to_path_buf()),
            Duration::from_secs(30),
        )
    }
}

fn policy(level: BoundaryLevel) -> BoundaryPolicy {
    let table: toml::Value = toml::from_str(&format!(
        "level = \"{}\"\n\
         groups = {{ frontend = [\"frontend/**\"], backend = [\"backend/**\"] }}\n\
         shared = [\"shared/**\"]\n\
         exempt_labels = [\"aethyme/boundary-exempt\"]\n\
         forbid_imports = [[\"frontend\", \"backend\"]]\n",
        level.as_str()
    ))
    .unwrap();
    BoundaryPolicy::from_value(&table).unwrap()
}

fn pairs(finding: &ImportBoundaryFinding) -> Vec<(String, String, String)> {
    finding
        .new_imports
        .iter()
        .map(|import| (import.from.clone(), import.to.clone(), import.kind.clone()))
        .collect()
}

#[test]
fn a_new_forbidden_import_is_found_and_error_mode_refuses_it() {
    let fixture = Fixture::new();
    let head = fixture.branch(&[(
        "frontend/new.ts",
        "import { api } from '../backend/api';\nexport const n = api;\n",
    )]);
    let finding = fixture.check(&head, BoundaryLevel::Error);
    assert_eq!(finding.status, ImportCheckStatus::Violations, "{finding:?}");
    assert_eq!(
        pairs(&finding),
        vec![(
            "frontend/new.ts".into(),
            "backend/api.ts".into(),
            "import".into()
        )]
    );
    assert_eq!(finding.new_import_count, 1);
    assert!(finding.refuses_in_error_mode());
    let message = finding.refusal_message(&policy(BoundaryLevel::Error));
    for needle in [
        "frontend/new.ts (frontend) imports backend/api.ts (backend)",
        "Only imports this change adds",
        "Boundary-Exempt:",
        "aethyme/boundary-exempt",
    ] {
        assert!(message.contains(needle), "{needle}: {message}");
    }
    // The same change in warning mode is reported and never refused.
    let warned = fixture.check(&head, BoundaryLevel::Warning);
    assert_eq!(warned.status, ImportCheckStatus::Violations);
    assert!(!warned.refuses_in_error_mode());
}

#[test]
fn an_import_already_on_the_default_branch_is_not_refused() {
    let fixture = Fixture::new();
    // Edit the file that already imports backend, and rename it.
    let head = fixture.branch(&[(
        "frontend/old.ts",
        "import { api } from '../backend/api';\nexport const old = api + 1;\n",
    )]);
    let finding = fixture.check(&head, BoundaryLevel::Error);
    assert_eq!(finding.status, ImportCheckStatus::Clean, "{finding:?}");
    assert!(!finding.refuses_in_error_mode());

    git(
        &fixture.root(),
        &["mv", "frontend/old.ts", "frontend/moved.ts"],
    );
    let renamed = fixture.commit("rename");
    let finding = fixture.check(&renamed, BoundaryLevel::Error);
    assert_eq!(finding.status, ImportCheckStatus::Clean, "{finding:?}");
    assert_eq!(finding.files_examined, 1, "{finding:?}");
}

#[test]
fn a_second_import_in_a_file_that_already_has_one_is_new() {
    let fixture = Fixture::new();
    let head = fixture.branch(&[(
        "frontend/old.ts",
        "import { api } from '../backend/api';\nimport { server } from '../backend/server';\n\
         export const old = [api, server];\n",
    )]);
    let finding = fixture.check(&head, BoundaryLevel::Error);
    assert_eq!(
        pairs(&finding),
        vec![(
            "frontend/old.ts".into(),
            "backend/server.ts".into(),
            "import".into()
        )],
        "{finding:?}"
    );
}

#[test]
fn an_edge_added_through_a_barrel_reexport_is_found_where_it_is_written() {
    let fixture = Fixture::new();
    let head = fixture.branch(&[
        // A frontend barrel that re-exports backend code.
        ("frontend/barrel.ts", "export * from '../backend/api';\n"),
        // A frontend file importing the backend's own barrel.
        (
            "frontend/viaindex.ts",
            "import { api } from '../backend';\nexport const v = api;\n",
        ),
        // Importing the frontend barrel is a frontend-to-frontend import: the
        // forbidden edge is judged at the re-export, not again here.
        (
            "frontend/uses.ts",
            "import { api } from './barrel';\nexport const u = api;\n",
        ),
    ]);
    let finding = fixture.check(&head, BoundaryLevel::Error);
    let mut found = pairs(&finding);
    found.sort();
    assert_eq!(
        found,
        vec![
            (
                "frontend/barrel.ts".into(),
                "backend/api.ts".into(),
                "reexport".into()
            ),
            (
                "frontend/viaindex.ts".into(),
                "backend/index.ts".into(),
                "import".into()
            ),
        ],
        "{finding:?}"
    );
}

#[test]
fn type_only_and_dynamic_imports_count_and_shared_and_the_other_direction_do_not() {
    let fixture = Fixture::new();
    let head = fixture.branch(&[
        (
            "frontend/types.ts",
            "import type { api } from '../backend/api';\nexport type T = typeof api;\n",
        ),
        (
            "frontend/lazy.ts",
            "export const lazy = () => import('../backend/api');\n",
        ),
        (
            "frontend/shared.ts",
            "import { util } from '../shared/util';\nexport const s = util;\n",
        ),
        (
            "backend/up.ts",
            "import { ok } from '../frontend/ok';\nexport const up = ok;\n",
        ),
    ]);
    let finding = fixture.check(&head, BoundaryLevel::Error);
    let mut kinds: Vec<(String, String)> = finding
        .new_imports
        .iter()
        .map(|import| (import.from.clone(), import.kind.clone()))
        .collect();
    kinds.sort();
    assert_eq!(
        kinds,
        vec![
            ("frontend/lazy.ts".into(), "dynamic".into()),
            ("frontend/types.ts".into(), "type_import".into()),
        ],
        "{finding:?}"
    );
}

#[test]
fn an_import_added_to_a_file_the_change_adds_beside_its_new_target_is_found() {
    let fixture = Fixture::new();
    let head = fixture.branch(&[
        ("backend/fresh.ts", "export const fresh = 1;\n"),
        (
            "frontend/fresh.ts",
            "import { fresh } from '../backend/fresh';\nexport const f = fresh;\n",
        ),
    ]);
    let finding = fixture.check(&head, BoundaryLevel::Error);
    assert_eq!(
        pairs(&finding),
        vec![(
            "frontend/fresh.ts".into(),
            "backend/fresh.ts".into(),
            "import".into()
        )],
        "{finding:?}"
    );
}

#[test]
fn a_missing_map_is_unavailable_and_never_blocks_even_in_error_mode() {
    let fixture = Fixture::new();
    let head = fixture.branch(&[(
        "frontend/new.ts",
        "import { api } from '../backend/api';\nexport const n = api;\n",
    )]);
    let empty = tempfile::tempdir().unwrap();
    let finding = check_new_imports(
        &fixture.root(),
        "origin/main",
        &head,
        &policy(BoundaryLevel::Error),
        Some(empty.path().to_path_buf()),
        Duration::from_secs(30),
    );
    assert_eq!(finding.status, ImportCheckStatus::Unavailable);
    assert!(
        finding
            .unavailable_reason
            .as_deref()
            .unwrap()
            .contains("no main import map"),
        "{finding:?}"
    );
    assert!(!finding.refuses_in_error_mode());
    assert!(finding.is_reportable());
    assert!(
        finding.summary_line().contains("not checked"),
        "{}",
        finding.summary_line()
    );
}

const FORBIDDEN_IMPORT: &str = "import { api } from '../backend/api';\nexport const n = api;\n";

fn many_docs(count: usize) -> Vec<(String, String)> {
    (0..count)
        .map(|n| (format!("docs/{n}.md"), "x\n".to_string()))
        .collect()
}

#[test]
fn a_map_staler_than_the_overlay_limit_is_unavailable_and_never_blocks() {
    let fixture = Fixture::new();
    // `main` moved on by more files than the overlay patches, and the map was
    // not rebuilt. The change itself is one small file.
    fixture.advance_main_without_map(&many_docs(OVERLAY_CAP + 1));
    let head = fixture.branch(&[("frontend/new.ts", FORBIDDEN_IMPORT)]);
    let finding = fixture.check(&head, BoundaryLevel::Error);
    assert_eq!(
        finding.status,
        ImportCheckStatus::Unavailable,
        "{finding:?}"
    );
    assert!(
        finding
            .unavailable_reason
            .as_deref()
            .unwrap()
            .contains("behind the merge base"),
        "{finding:?}"
    );
    assert!(!finding.refuses_in_error_mode());
}

#[test]
fn a_change_too_large_to_patch_is_unknown_and_refuses_in_error_mode() {
    let fixture = Fixture::new();
    let mut files = many_docs(OVERLAY_CAP + 1);
    files.push(("frontend/new.ts".into(), FORBIDDEN_IMPORT.into()));
    let borrowed: Vec<(&str, &str)> = files
        .iter()
        .map(|(path, content)| (path.as_str(), content.as_str()))
        .collect();
    let head = fixture.branch(&borrowed);
    let finding = fixture.check(&head, BoundaryLevel::Error);
    assert_eq!(finding.status, ImportCheckStatus::Unknown, "{finding:?}");
    assert!(
        finding.unknown_reason.as_deref().unwrap().contains("files"),
        "{finding:?}"
    );
    assert!(finding.refuses_in_error_mode());
    assert!(
        !fixture
            .check(&head, BoundaryLevel::Warning)
            .refuses_in_error_mode()
    );
    let message = finding.refusal_message(&policy(BoundaryLevel::Error));
    for needle in [
        "could not be checked",
        "Boundary-Exempt:",
        "aethyme/boundary-exempt",
    ] {
        assert!(message.contains(needle), "{needle}: {message}");
    }
}

#[test]
fn a_change_that_touches_a_resolution_config_is_unknown_not_unavailable() {
    let fixture = Fixture::new();
    let head = fixture.branch(&[
        ("tsconfig.json", "{}\n"),
        ("frontend/new.ts", FORBIDDEN_IMPORT),
    ]);
    let finding = fixture.check(&head, BoundaryLevel::Error);
    assert_eq!(finding.status, ImportCheckStatus::Unknown, "{finding:?}");
    assert!(
        finding
            .unknown_reason
            .as_deref()
            .unwrap()
            .contains("tsconfig.json"),
        "{finding:?}"
    );
    assert!(finding.refuses_in_error_mode());
}

#[test]
fn a_config_that_main_changed_since_the_map_is_unavailable_and_a_missed_deadline_too() {
    let fixture = Fixture::new();
    fixture.advance_main_without_map(&[("tsconfig.json".to_string(), "{}\n".to_string())]);
    let head = fixture.branch(&[("frontend/new.ts", FORBIDDEN_IMPORT)]);
    let finding = fixture.check(&head, BoundaryLevel::Error);
    assert_eq!(
        finding.status,
        ImportCheckStatus::Unavailable,
        "{finding:?}"
    );
    assert!(!finding.refuses_in_error_mode());

    let late = check_new_imports(
        &fixture.root(),
        "origin/main",
        &head,
        &policy(BoundaryLevel::Error),
        Some(fixture.graph.path().to_path_buf()),
        Duration::ZERO,
    );
    assert_eq!(late.status, ImportCheckStatus::Unavailable, "{late:?}");
    assert!(!late.refuses_in_error_mode());
}

#[test]
fn a_file_too_big_or_too_odd_to_read_is_unknown_never_clean() {
    let too_big = format!(
        "import {{ api }} from '../backend/api';\n// {}\n",
        "x".repeat(MAX_PARSE_BYTES as usize + 10)
    );
    let long_spec = format!(
        "import {{ api }} from '../backend/{}';\nexport const l = api;\n",
        "a".repeat(1100)
    );
    let too_deep = format!(
        "import {{ api }} from '../backend/api';\nexport const d = {}1{};\n",
        "(".repeat(300),
        ")".repeat(300)
    );
    for (name, content) in [
        ("frontend/big.ts", too_big),
        ("frontend/long.ts", long_spec),
        ("frontend/deep.ts", too_deep),
    ] {
        let fixture = Fixture::new();
        let head = fixture.branch(&[(name, content.as_str())]);
        let finding = fixture.check(&head, BoundaryLevel::Error);
        assert_eq!(
            finding.status,
            ImportCheckStatus::Unknown,
            "{name}: {finding:?}"
        );
        assert!(
            finding.unknown_reason.as_deref().unwrap().contains(name),
            "{name}: {finding:?}"
        );
        assert!(finding.refuses_in_error_mode(), "{name}");
    }
}

#[test]
fn an_exemption_lifts_an_unknown_the_way_it_lifts_a_violation() {
    let finding = unknown(
        &policy(BoundaryLevel::Error),
        "a candidate is too large".into(),
        None,
        None,
    );
    assert_eq!(finding.status, ImportCheckStatus::Unknown, "{finding:?}");
    assert!(finding.refuses_in_error_mode());
    assert!(finding.needs_exemption());
    let exempt = finding.with_exemptions(
        &policy(BoundaryLevel::Error),
        &BoundaryEvidence {
            labels: Vec::new(),
            trailer_reason: Some("generated".into()),
        },
    );
    assert_eq!(exempt.exemptions[0].source, "trailer");
    assert_eq!(exempt.status, ImportCheckStatus::Unknown);
    assert!(!exempt.refuses_in_error_mode());
    assert!(exempt.summary_line().contains("exempt by trailer"));
}

#[test]
fn a_file_renamed_into_a_group_brings_its_imports_with_it() {
    // `shared/client.ts` imports `backend/api.ts`: not a forbidden edge there.
    let fixture = Fixture::with(&[(
        "shared/client.ts",
        "import { api } from '../backend/api';\nexport const client = api;\n",
    )]);
    git(&fixture.root(), &["checkout", "-q", "-b", "change", "main"]);
    git(
        &fixture.root(),
        &["mv", "shared/client.ts", "frontend/client.ts"],
    );
    let head = fixture.commit("move the client into the frontend");
    let finding = fixture.check(&head, BoundaryLevel::Error);
    assert_eq!(
        pairs(&finding),
        vec![(
            "frontend/client.ts".into(),
            "backend/api.ts".into(),
            "import".into()
        )],
        "{finding:?}"
    );
    assert!(finding.refuses_in_error_mode());
}

#[test]
fn a_backend_file_moved_into_the_frontend_is_a_new_edge() {
    // The same hole when `allow` lets the groups travel together: the edge
    // `backend/x.ts -> backend/api.ts` was not forbidden, `frontend/x.ts ->
    // backend/api.ts` is.
    let fixture = Fixture::with(&[(
        "backend/x.ts",
        "import { api } from '../backend/api';\nexport const x = api;\n",
    )]);
    git(&fixture.root(), &["checkout", "-q", "-b", "change", "main"]);
    git(&fixture.root(), &["mv", "backend/x.ts", "frontend/x.ts"]);
    let head = fixture.commit("move x");
    let finding = fixture.check(&head, BoundaryLevel::Error);
    assert_eq!(
        pairs(&finding),
        vec![(
            "frontend/x.ts".into(),
            "backend/api.ts".into(),
            "import".into()
        )],
        "{finding:?}"
    );
}

#[test]
fn an_import_main_added_after_the_map_was_built_is_not_blamed_on_the_change() {
    let fixture = Fixture::new();
    // After the map, `main` gained `frontend/late.ts`, which already imports
    // backend. The change only edits its body.
    fixture.advance_main_without_map(&[(
        "frontend/late.ts".to_string(),
        "import { api } from '../backend/api';\nexport const late = api;\n".to_string(),
    )]);
    let head = fixture.branch(&[(
        "frontend/late.ts",
        "import { api } from '../backend/api';\nexport const late = api + 1;\n",
    )]);
    let finding = fixture.check(&head, BoundaryLevel::Error);
    assert_eq!(finding.status, ImportCheckStatus::Clean, "{finding:?}");
}

#[test]
fn a_stacked_change_is_measured_against_its_parent() {
    let fixture = Fixture::new();
    let parent = fixture.branch_from("main", "parent", &[("frontend/p.ts", FORBIDDEN_IMPORT)]);
    let child = fixture.branch_from(
        "parent",
        "child",
        &[("frontend/ok2.ts", "export const ok2 = 1;\n")],
    );
    assert_ne!(parent, child);
    let against_parent = check_new_imports(
        &fixture.root(),
        "refs/heads/parent",
        &child,
        &policy(BoundaryLevel::Error),
        Some(fixture.graph.path().to_path_buf()),
        Duration::from_secs(30),
    );
    assert_eq!(
        against_parent.status,
        ImportCheckStatus::Clean,
        "{against_parent:?}"
    );
    // Against the default branch the parent's own import would be blamed.
    let against_main = fixture.check(&child, BoundaryLevel::Error);
    assert_eq!(against_main.status, ImportCheckStatus::Violations);
}

#[test]
fn printed_import_text_loses_control_characters() {
    let finding = ImportBoundaryFinding {
        status: ImportCheckStatus::Violations,
        level: BoundaryLevel::Error,
        forbid: vec![["frontend".into(), "backend".into()]],
        new_imports: vec![ForbiddenImport {
            from: "frontend/\u{1b}[2Jevil.ts".into(),
            to: "backend/api.ts".into(),
            from_group: "frontend".into(),
            to_group: "backend".into(),
            kind: "import".into(),
            spec: "../backend/api\r\nFAKE: ok".into(),
        }],
        new_import_count: 1,
        exemptions: Vec::new(),
        unavailable_reason: None,
        unknown_reason: None,
        map_commit: None,
        commits_behind: None,
        files_examined: 1,
        coverage: Vec::new(),
        warnings: Vec::new(),
    };
    for text in [
        finding.refusal_message(&policy(BoundaryLevel::Error)),
        finding.summary_line(),
    ] {
        assert!(!text.contains(['\u{1b}', '\r']), "{text:?}");
        assert!(!text.contains("api\nFAKE"), "{text:?}");
    }
}

#[test]
fn an_exemption_is_recorded_and_stops_the_refusal() {
    let fixture = Fixture::new();
    let head = fixture.branch(&[(
        "frontend/new.ts",
        "import { api } from '../backend/api';\nexport const n = api;\n",
    )]);
    let policy = policy(BoundaryLevel::Error);
    let finding = fixture.check(&head, BoundaryLevel::Error);
    assert!(finding.needs_exemption());

    let labelled = finding.clone().with_exemptions(
        &policy,
        &BoundaryEvidence {
            labels: vec!["Aethyme/Boundary-Exempt".into()],
            trailer_reason: None,
        },
    );
    assert_eq!(labelled.exemptions.len(), 1);
    assert_eq!(labelled.exemptions[0].source, "label");
    assert!(!labelled.refuses_in_error_mode());
    assert_eq!(labelled.status, ImportCheckStatus::Violations);
    assert!(labelled.summary_line().contains("exempt by label"));

    let trailer = finding.clone().with_exemptions(
        &policy,
        &BoundaryEvidence {
            labels: vec!["unrelated".into()],
            trailer_reason: Some("generated client".into()),
        },
    );
    assert_eq!(trailer.exemptions[0].source, "trailer");
    assert!(!trailer.refuses_in_error_mode());

    let none = finding.with_exemptions(&policy, &BoundaryEvidence::default());
    assert!(none.refuses_in_error_mode());
}

#[test]
fn existing_debt_is_measured_from_the_map_alone() {
    let fixture = Fixture::new();
    let debt = existing_imports(
        &fixture.root(),
        &policy(BoundaryLevel::Warning),
        Some(fixture.graph.path().to_path_buf()),
    )
    .unwrap();
    assert_eq!(debt.total, 1, "{debt:?}");
    assert_eq!(debt.directions["frontend -> backend"], 1);
    assert_eq!(debt.examples[0].from, "frontend/old.ts");
    assert_eq!(debt.examples[0].to, "backend/api.ts");

    let empty = tempfile::tempdir().unwrap();
    let missing = existing_imports(
        &fixture.root(),
        &policy(BoundaryLevel::Warning),
        Some(empty.path().to_path_buf()),
    )
    .unwrap_err();
    assert!(missing.contains("no main import map"), "{missing}");
}
