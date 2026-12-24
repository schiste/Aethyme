use super::super::*;
use super::{enabled, measure, supported};
use std::path::Path;

const ON: &str = "[review.file_rules]\nrust = true\n";

fn functions(count: usize) -> String {
    (0..count).map(|n| format!("fn f{n}() {{}}\n")).collect()
}

fn git(root: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .current_dir(root)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// The report for one commit that turns the `base` files into the `head` ones;
/// a head file with no text is deleted.
fn change(config: &str, base: &[(&str, String)], head: &[(&str, String)]) -> FileRuleReport {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "--quiet"]);
    for (files, message) in [(base, "base"), (head, "head")] {
        for (path, text) in files {
            let file = root.join(path);
            if text.is_empty() {
                std::fs::remove_file(file).unwrap();
            } else {
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, text).unwrap();
            }
        }
        git(root, &["add", "--all"]);
        git(root, &["commit", "--quiet", "--allow-empty", "-m", message]);
    }
    check(root, "HEAD~1", "HEAD", Some(config)).expect("the rules are on")
}

#[test]
fn rust_is_skipped_until_the_repository_opts_in() {
    let head = [("src/new.rs", functions(5))];
    for config in ["", "[review.file_rules]\nrust = false\n"] {
        let report = change(config, &[], &head);
        assert!(!report.blocked, "{config}");
        assert_eq!((report.files_checked, report.files_skipped), (0, 1));
    }
    let report = change(ON, &[], &head);
    assert!(report.blocked);
    assert_eq!(report.findings[0].path, "src/new.rs");
    assert_eq!(
        (report.findings[0].base, report.findings[0].head),
        (None, 5)
    );
}

#[test]
fn an_oversized_rust_file_blocks_only_when_it_grows() {
    let base = [("src/old.rs", functions(6))];
    let edited = functions(6).replace("fn f0() {}", "fn f0() { () }");
    assert!(!change(ON, &base, &[("src/old.rs", edited)]).blocked);
    let grown = change(ON, &base, &[("src/old.rs", functions(7))]);
    assert!(grown.blocked);
    assert_eq!(grown.findings[0].base, Some(6));
}

#[test]
fn a_split_passes_only_when_each_new_rust_file_is_within_the_limit() {
    let base = [("src/big.rs", functions(8))];
    let other = |count: usize| {
        (0..count)
            .map(|n| format!("fn moved{n}() {{ let _ = {n}; }}\n"))
            .collect::<String>()
    };
    let within = [("src/big.rs", functions(4)), ("src/big/part.rs", other(4))];
    assert!(!change(ON, &base, &within).blocked);
    let over = [("src/big.rs", functions(3)), ("src/big/part.rs", other(5))];
    let report = change(ON, &base, &over);
    assert!(report.blocked);
    assert_eq!(report.findings.len(), 1, "{:?}", report.findings);
    assert_eq!(report.findings[0].path, "src/big/part.rs");
    // Moved whole, the file keeps its base.
    let moved = [
        ("src/big.rs", String::new()),
        ("src/moved.rs", functions(8)),
    ];
    assert!(!change(ON, &base, &moved).blocked);
}

#[test]
fn a_long_rust_file_warns_and_an_invalid_opt_in_leaves_rust_out() {
    let long = change(
        ON,
        &[],
        &[("src/long.rs", "const A: u8 = 1;\n".repeat(401))],
    );
    assert!(!long.blocked);
    assert_eq!(long.findings[0].rule, FileRule::Lines);
    assert_eq!(long.findings[0].severity, FileRuleLevel::Warning);
    let invalid = change(
        "[review.file_rules]\nrust = \"yes\"\nmax_functions = 6\n",
        &[],
        &[("src/new.rs", functions(7))],
    );
    assert!(!invalid.blocked);
    assert_eq!((invalid.files_checked, invalid.max_functions), (0, 6));
    assert!(
        invalid.notices[0].contains("[review.file_rules]"),
        "{:?}",
        invalid.notices
    );
}

#[test]
fn k5_alone_still_measures_rust() {
    const NAME: &str = "file_rules::rust::tests::k5_alone_still_measures_rust";
    if std::env::var("AETHYME_KNOWLEDGE_K5").as_deref() == Ok("1") {
        assert!(enabled(false));
        assert!(FileRulesPolicy::default().applies_to("src/lib.rs"));
        return;
    }
    // A child process, so no other test sees the variable.
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", NAME])
        .env("AETHYME_KNOWLEDGE_K5", "1")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
}

#[test]
fn test_only_rust_items_are_not_counted() {
    for gate in [
        "#[cfg(test)]",
        "#[cfg(all(test, unix))]",
        "#[cfg(all(unix, test))]",
        "#[cfg(all(test, any(target_os = \"macos\", target_os = \"linux\")))]",
    ] {
        let source = format!("{gate}\nmod t {{ fn helper() {{}} }}\n");
        assert_eq!(measure(source.as_bytes()).functions, 0, "{gate}");
    }
    let flavored = "#[tokio::test(flavor = \"multi_thread\")]\nasync fn t() {}\n";
    assert_eq!(measure(flavored.as_bytes()).functions, 0);
    for gate in [
        "#[cfg(any(unix, test))]",
        "#[cfg(all(not(test), unix))]",
        "#[cfg(all(unix, any(windows, test)))]",
    ] {
        let source = format!("{gate}\nfn shipped() {{}}\n");
        assert_eq!(measure(source.as_bytes()).functions, 1, "{gate}");
    }
}

#[test]
fn rust_shape_ratchet_applies_after_a_rename_and_preserves_existing_debt() {
    let policy = FileRulesPolicy::default();
    let five = b"fn a(){} fn b(){} fn c(){} fn d(){} fn e(){}";
    let mut sample = FileSample {
        path: "src/lib.rs".into(),
        old_path: None,
        base: None,
        head: measure(five),
    };
    let findings = evaluate(&policy, std::slice::from_ref(&sample));
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].severity, FileRuleLevel::Error);
    sample.old_path = Some("src/old.rs".into());
    sample.base = Some(measure(five));
    assert!(evaluate(&policy, &[sample]).is_empty());
}

#[test]
fn rust_shape_exclusions_and_size_warning_are_distinct() {
    assert!(supported("src/lib.rs"));
    assert!(!supported("src/tests.rs"));
    assert!(!supported("target/debug/build/gen.rs"));
    assert!(default_excluded("tests/foo.rs"));
    assert!(measure(&[255]).partial);
    let sample = FileSample {
        path: "src/lib.rs".into(),
        old_path: None,
        base: None,
        head: measure("const A:u8=1;\n".repeat(401).as_bytes()),
    };
    let findings = evaluate(&FileRulesPolicy::default(), &[sample]);
    assert_eq!(findings[0].rule, FileRule::Lines);
    assert_eq!(findings[0].severity, FileRuleLevel::Warning);
}
