use super::*;
use std::fs;

#[test]
fn exact_path_outranks_full_prefix_and_skips_unrelated_files() {
    let mut paths: Vec<String> = (0..4096).map(|i| format!("a/{i}.md")).collect();
    paths.push("z/late.md".into());
    assert!(native_scan::prioritize(
        &mut paths,
        "z/late.md#limits",
        "read"
    ));
    assert_eq!(paths, ["z/late.md"]);
}

#[test]
fn filename_relevance_and_visibility_precede_opening_files() {
    let excluded = BTreeSet::from(["docs/private.md".to_string()]);
    let mut paths = [
        "a/other.md",
        "b/network.rs",
        "docs/private.md",
        "generated/help.md",
        "z/network-timeouts.md",
    ]
    .map(str::to_string)
    .to_vec();
    paths.retain(|p| native_scan::eligible(p, &excluded));
    assert!(!native_scan::prioritize(
        &mut paths,
        "network timeouts",
        "search"
    ));
    assert_eq!(
        paths,
        ["z/network-timeouts.md", "b/network.rs", "a/other.md"]
    );
}

#[test]
fn oversize_does_not_spend_the_budget_and_exact_fit_is_valid() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().canonicalize().unwrap();
    fs::write(dir.join("huge.md"), vec![b'a'; 256 * 1024 + 1]).unwrap();
    fs::write(dir.join("fit.md"), "12345678").unwrap();
    let mut scan = native_scan::Scan {
        bytes_read: 4 * 1024 * 1024 - 8,
        ..Default::default()
    };
    assert!(scan.read(&dir, "huge.md").is_none());
    assert_eq!(scan.file_limit, 1);
    assert_eq!(scan.read(&dir, "fit.md").as_deref(), Some("12345678"));
    assert!(scan.read(&dir, "fit.md").is_none());
    assert_eq!(scan.byte_limit, 1);
    assert_eq!(scan.bytes_read, 4 * 1024 * 1024);
}

#[test]
fn bounded_scan_reports_real_exclusions_without_false_completeness() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().canonicalize().unwrap();
    for i in 0..18 {
        fs::write(dir.join(format!("{i}.txt")), vec![b'a'; 256 * 1024]).unwrap();
    }
    fs::write(
        dir.join("z-last.md"),
        "# Document limit\nUse a bounded reading allowance.\n",
    )
    .unwrap();
    fs::write(dir.join("a.md"), "# Reading tips\nChoose an allowance.\n").unwrap();
    let mut catalog = Catalog::default();
    local::collect(
        &dir,
        &mut catalog,
        "document limit",
        "search",
        Instant::now() + Duration::from_secs(10),
    );
    assert!(catalog.incomplete);
    assert_eq!(
        rank::search(&catalog, "reading allowance", "search", 1)["citations"][0]["path"],
        "z-last.md"
    );
    assert!(catalog.scan.byte_limit > 0);
    assert!(catalog.scan.bytes_read <= 4 * 1024 * 1024);
    assert_eq!(
        rank::search(&catalog, "document limit", "search", 1)["citations"][0]["path"],
        "z-last.md"
    );
}
