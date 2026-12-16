//! Rust and PHP rules end to end, and the warning for languages without a
//! resolver.

use super::*;

fn policy_over(groups: &str, forbid: &str) -> BoundaryPolicy {
    let table: toml::Value = toml::from_str(&format!(
        "level = \"error\"\ngroups = {{ {groups} }}\nforbid_imports = [{forbid}]\n"
    ))
    .unwrap();
    BoundaryPolicy::from_value(&table).unwrap()
}

fn check_with(fixture: &Fixture, head: &str, policy: &BoundaryPolicy) -> ImportBoundaryFinding {
    check_new_imports(
        &fixture.root(),
        "origin/main",
        head,
        policy,
        Some(fixture.graph.path().to_path_buf()),
        Duration::from_secs(30),
    )
}

const RUST_GROUPS: &str = "web = [\"crates/web/**\"], db = [\"crates/db/**\"]";

fn rust_fixture() -> Fixture {
    Fixture::with(&[
        ("crates/web/Cargo.toml", "[package]\nname = \"web\"\n"),
        ("crates/web/src/lib.rs", "pub mod page;\n"),
        ("crates/web/src/page.rs", "pub fn page() {}\n"),
        ("crates/db/Cargo.toml", "[package]\nname = \"my-db\"\n"),
        ("crates/db/src/lib.rs", "pub mod query;\n"),
        ("crates/db/src/query.rs", "pub struct Q;\n"),
    ])
}

#[test]
fn a_rust_file_importing_across_a_forbidden_direction_is_reported() {
    let fixture = rust_fixture();
    let policy = policy_over(RUST_GROUPS, "[\"web\", \"db\"]");
    let head = fixture.branch(&[
        ("crates/web/src/bad.rs", "use my_db::query::Q;\n"),
        (
            "crates/web/src/fine.rs",
            "use serde::Serialize;\nuse crate::page::page;\n",
        ),
    ]);
    let finding = check_with(&fixture, &head, &policy);
    assert_eq!(finding.status, ImportCheckStatus::Violations, "{finding:?}");
    assert_eq!(
        pairs(&finding),
        vec![(
            "crates/web/src/bad.rs".into(),
            "crates/db/src/query.rs".into(),
            "import".into()
        )]
    );
    // Two Rust files were read; three imports, one of them external.
    let rust = finding
        .coverage
        .iter()
        .find(|scan| scan.language == "rust")
        .unwrap_or_else(|| panic!("{finding:?}"));
    assert_eq!(
        (rust.files_scanned, rust.imports, rust.unresolved_imports),
        (2, 3, 1),
        "{finding:?}"
    );
    assert!(finding.warnings.is_empty(), "{finding:?}");
}

#[test]
fn a_rust_import_inside_the_group_is_clean() {
    let fixture = rust_fixture();
    let policy = policy_over(RUST_GROUPS, "[\"web\", \"db\"]");
    let head = fixture.branch(&[("crates/web/src/fine.rs", "use crate::page::page;\n")]);
    let finding = check_with(&fixture, &head, &policy);
    assert_eq!(finding.status, ImportCheckStatus::Clean, "{finding:?}");
}

const PHP_GROUPS: &str = "web = [\"web/**\"], app = [\"app/**\"]";
const COMPOSER: &str = "{\"autoload\": {\"psr-4\": {\"App\\\\\": \"app/\"}}}";

#[test]
fn a_php_file_importing_across_a_forbidden_direction_is_reported() {
    let fixture = Fixture::with(&[
        ("composer.json", COMPOSER),
        (
            "app/Db/Conn.php",
            "<?php\nnamespace App\\Db;\nclass Conn {}\n",
        ),
        ("web/index.php", "<?php\n"),
    ]);
    let policy = policy_over(PHP_GROUPS, "[\"web\", \"app\"]");
    let head = fixture.branch(&[(
        "web/page.php",
        "<?php\nuse App\\Db\\{Conn};\nuse Vendor\\Lib;\nrequire __DIR__ . '/index.php';\n",
    )]);
    let finding = check_with(&fixture, &head, &policy);
    assert_eq!(finding.status, ImportCheckStatus::Violations, "{finding:?}");
    assert_eq!(
        pairs(&finding),
        vec![(
            "web/page.php".into(),
            "app/Db/Conn.php".into(),
            "import".into()
        )]
    );
    let php = finding
        .coverage
        .iter()
        .find(|scan| scan.language == "php")
        .unwrap_or_else(|| panic!("{finding:?}"));
    assert_eq!(
        (php.files_scanned, php.imports, php.unresolved_imports),
        (1, 3, 1),
        "{finding:?}"
    );
}

#[test]
fn a_rule_over_a_language_without_a_resolver_warns_instead_of_passing_silently() {
    let fixture = Fixture::with(&[("frontend/server.go", "package main\n")]);
    let head = fixture.branch(&[("frontend/ok2.ts", "export const x = 1;\n")]);
    let finding = fixture.check(&head, BoundaryLevel::Error);
    assert_eq!(finding.status, ImportCheckStatus::Clean, "{finding:?}");
    assert_eq!(finding.warnings.len(), 1, "{finding:?}");
    let warning = &finding.warnings[0];
    for needle in ["frontend -> backend", "1 Go file(s)", "frontend/server.go"] {
        assert!(warning.contains(needle), "{needle}: {warning}");
    }
    assert!(finding.is_reportable());
    assert!(finding.summary_line().contains("Warning:"));

    let debt = existing_imports(
        &fixture.root(),
        &policy(BoundaryLevel::Warning),
        Some(fixture.graph.path().to_path_buf()),
    )
    .unwrap();
    assert_eq!(debt.warnings.len(), 1, "{debt:?}");
    assert!(
        debt.coverage
            .iter()
            .any(|scan| scan.language == "typescript" && scan.files_scanned == 2),
        "{debt:?}"
    );
}

#[test]
fn a_change_to_a_cargo_manifest_is_unknown_like_any_resolution_config() {
    let fixture = rust_fixture();
    let policy = policy_over(RUST_GROUPS, "[\"web\", \"db\"]");
    let head = fixture.branch(&[("crates/web/Cargo.toml", "[package]\nname = \"web2\"\n")]);
    let finding = check_with(&fixture, &head, &policy);
    assert_eq!(finding.status, ImportCheckStatus::Unknown, "{finding:?}");
    let reason = finding.unknown_reason.unwrap();
    assert!(reason.contains("Cargo.toml"), "{reason}");
}

#[test]
fn a_version_bump_or_dependency_edit_does_not_degrade_the_check() {
    let fixture = rust_fixture();
    let policy = policy_over(RUST_GROUPS, "[\"web\", \"db\"]");
    let head = fixture.branch(&[
        (
            "crates/web/Cargo.toml",
            "# bumped\n[package]\nname = \"web\"\nversion = \"2.0.0\"\n\n[dependencies]\nserde = \"1\"\n",
        ),
        ("crates/web/src/bad.rs", "use my_db::query::Q;\n"),
    ]);
    let finding = check_with(&fixture, &head, &policy);
    assert_eq!(finding.status, ImportCheckStatus::Violations, "{finding:?}");
}

#[test]
fn a_changed_lib_path_or_package_name_or_unparseable_manifest_is_unknown() {
    let policy = policy_over(RUST_GROUPS, "[\"web\", \"db\"]");
    for manifest in [
        "[package]\nname = \"web\"\n\n[lib]\npath = \"src/other.rs\"\n",
        "[package]\nname = \"renamed\"\n",
        "[package\nname = \"web\"\n",
    ] {
        let fixture = rust_fixture();
        let head = fixture.branch(&[("crates/web/Cargo.toml", manifest)]);
        let finding = check_with(&fixture, &head, &policy);
        assert_eq!(
            finding.status,
            ImportCheckStatus::Unknown,
            "{manifest}: {finding:?}"
        );
    }
}

#[test]
fn a_changed_psr4_map_is_unknown_and_other_composer_edits_are_not() {
    let policy = policy_over(PHP_GROUPS, "[\"web\", \"app\"]");
    let files = [
        ("composer.json", COMPOSER),
        (
            "app/Db/Conn.php",
            "<?php\nnamespace App\\Db;\nclass Conn {}\n",
        ),
    ];
    let fixture = Fixture::with(&files);
    let moved = "{\"autoload\": {\"psr-4\": {\"App\\\\\": \"elsewhere/\"}}}";
    let head = fixture.branch(&[("composer.json", moved)]);
    let finding = check_with(&fixture, &head, &policy);
    assert_eq!(finding.status, ImportCheckStatus::Unknown, "{finding:?}");

    let fixture = Fixture::with(&files);
    let described = "{\"name\": \"x/y\", \"version\": \"3\", \"autoload\": {\"psr-4\": {\"App\\\\\": \"app/\"}}}";
    let head = fixture.branch(&[
        ("composer.json", described),
        ("web/page.php", "<?php\nuse App\\Db\\Conn;\n"),
    ]);
    let finding = check_with(&fixture, &head, &policy);
    assert_eq!(finding.status, ImportCheckStatus::Violations, "{finding:?}");
}

#[test]
fn a_rust_path_nothing_declares_is_unknown_not_clean() {
    let policy = policy_over(RUST_GROUPS, "[\"web\", \"db\"]");
    for source in [
        "use mystery::Thing;\n",
        "fn f() { let _ = hidden::crate_fn(); }\n",
        "mod ghost;\n",
        "include!(\"../../../outside/gen.rs\");\n",
    ] {
        let fixture = rust_fixture();
        let head = fixture.branch(&[("crates/web/src/bad.rs", source)]);
        let finding = check_with(&fixture, &head, &policy);
        assert_eq!(
            finding.status,
            ImportCheckStatus::Unknown,
            "{source}: {finding:?}"
        );
    }
    // A standard-library path stays clean; so does a declared dependency.
    let fixture = rust_fixture();
    let head = fixture.branch(&[("crates/web/src/ok.rs", "use std::fmt;\nuse crate::bad;\n")]);
    let finding = check_with(&fixture, &head, &policy);
    assert_ne!(finding.status, ImportCheckStatus::Unknown, "{finding:?}");
}

#[test]
fn a_rust_path_expression_across_a_forbidden_direction_is_reported() {
    let policy = policy_over(RUST_GROUPS, "[\"web\", \"db\"]");
    let fixture = rust_fixture();
    let head = fixture.branch(&[(
        "crates/web/src/bad.rs",
        "fn f() { let _ = my_db::query::Q::new(); }\n",
    )]);
    let finding = check_with(&fixture, &head, &policy);
    assert_eq!(finding.status, ImportCheckStatus::Violations, "{finding:?}");
}
