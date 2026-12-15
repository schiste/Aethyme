use std::path::Path;

use aethyme_graph_storage::{
    GraphCoverage, GraphUnit, UnitCoverageStatus, UnitPosition, write_coverage_artifacts,
};

use super::patch::LineRange;
use super::symbols::units_touching;
use super::*;

fn unit(path: &str, name: &str, start: u32, end: u32) -> GraphUnit {
    GraphUnit {
        path: path.into(),
        symbol_identity: Some(name.into()),
        kind: "function".into(),
        language: "rust".into(),
        parser: None,
        start: UnitPosition {
            line: start,
            byte_offset: u64::from(start) * 10,
        },
        end: UnitPosition {
            line: end,
            byte_offset: u64::from(end) * 10,
        },
        content_digest: format!("digest-{name}"),
        graph_node_ref: format!("node-{name}"),
        coverage_status: UnitCoverageStatus::Parsed,
    }
}

fn names(units: Vec<&GraphUnit>) -> Vec<String> {
    units
        .iter()
        .map(|u| u.symbol_identity.clone().unwrap())
        .collect()
}

fn touching(units: &[GraphUnit], ranges: &[(u32, u32)]) -> Vec<String> {
    let refs: Vec<&GraphUnit> = units.iter().collect();
    let ranges: Vec<_> = ranges
        .iter()
        .map(|&(start, end)| LineRange { start, end })
        .collect();
    names(units_touching(&refs, &ranges))
}

#[test]
fn range_touching_first_and_last_line_overlaps() {
    let units = [unit("a.rs", "f", 10, 20)];
    assert_eq!(touching(&units, &[(10, 10)]), ["f"]);
    assert_eq!(touching(&units, &[(20, 25)]), ["f"]);
    assert_eq!(touching(&units, &[(1, 10)]), ["f"]);
    assert!(touching(&units, &[(21, 30)]).is_empty());
    assert!(touching(&units, &[(1, 9)]).is_empty());
}

#[test]
fn nested_method_wins_over_enclosing_class() {
    let units = [
        unit("a.rs", "Class", 1, 40),
        unit("a.rs", "m1", 5, 10),
        unit("a.rs", "m2", 12, 20),
    ];
    assert_eq!(touching(&units, &[(6, 7)]), ["m1"]);
    // Entirely covered by the methods: container is not reported.
    assert_eq!(touching(&units, &[(5, 10), (12, 20)]), ["m1", "m2"]);
    // A range crossing the gap between them also touches the class.
    assert_eq!(touching(&units, &[(5, 20)]), ["Class", "m1", "m2"]);
    // A line between the methods belongs to the class alone.
    assert_eq!(touching(&units, &[(11, 11)]), ["Class"]);
    // A range spanning a class-only line and a method reports both.
    assert_eq!(touching(&units, &[(2, 6)]), ["Class", "m1"]);
}

#[test]
fn identical_spans_are_both_kept_and_duplicates_collapse() {
    let units = [unit("a.rs", "a", 3, 6), unit("a.rs", "b", 3, 6)];
    assert_eq!(touching(&units, &[(3, 3), (4, 5)]), ["a", "b"]);
}

fn fixture(revision: &str, units: &[GraphUnit]) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    let mut coverage = GraphCoverage::unavailable("fixture-engine");
    coverage.available = true;
    coverage.source_revision = Some(revision.into());
    coverage.indexed_revision = Some(revision.into());
    coverage.source_tree_sha256 = Some("tree".into());
    coverage.indexed_tree_sha256 = Some("tree".into());
    coverage.coverage_mode = "complete".into();
    coverage.safe_to_use = true;
    coverage.gaps.clear();
    coverage.unit_count = units.len() as u64;
    write_coverage_artifacts(root.path(), &coverage, units).unwrap();
    root
}

struct Empty;
impl GraphImpactProvider for Empty {
    fn name(&self) -> &str {
        "empty"
    }
    fn lookup(&self, _: &GraphImpactQuery<'_>) -> GraphImpactLookup {
        GraphImpactLookup::ready(vec![], false, "fixture")
    }
}

fn report(root: &Path, rev: &str, patch: &str, budget: usize) -> GraphImpactReport {
    let parsed = parse_patch(patch).unwrap();
    let files = parse_diff_text(patch).unwrap();
    revision_bound_impact_report_for_patch(
        root,
        rev,
        rev,
        &files,
        Some(&parsed),
        GraphImpactMode::Calls,
        budget,
        &Empty,
    )
    .unwrap()
}

const PATCH: &str =
    "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -12,1 +12,1 @@\n-x\n+y\n";

#[test]
fn report_lists_touched_symbol_with_base_digest() {
    let units = [unit("src/a.rs", "f", 1, 8), unit("src/a.rs", "g", 10, 15)];
    let root = fixture("rev1", &units);
    let report = report(root.path(), "rev1", PATCH, 64);
    assert_eq!(
        report.changed_symbols_status,
        GraphImpactChangedSymbolsStatus::Ok
    );
    assert_eq!(report.changed_symbols.len(), 1);
    let symbol = &report.changed_symbols[0];
    assert_eq!(
        (
            symbol.node_ref.as_str(),
            symbol.base_content_digest.as_str(),
            symbol.start_line,
            symbol.end_line
        ),
        ("node-g", "digest-g", 10, 15)
    );
    assert_eq!(report.schema_version, 1);
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["changed_symbols_status"], "ok");
}

#[test]
fn stale_or_missing_units_degrade_without_failing() {
    let units = [unit("src/a.rs", "g", 10, 15)];
    let root = fixture("rev1", &units);
    let stale = report(root.path(), "rev2", PATCH, 64);
    assert!(stale.changed_symbols.is_empty());
    assert_eq!(
        stale.changed_symbols_status,
        GraphImpactChangedSymbolsStatus::Unavailable
    );
    let empty = tempfile::tempdir().unwrap();
    let missing = report(empty.path(), "rev1", PATCH, 64);
    assert_eq!(
        missing.changed_symbols_status,
        GraphImpactChangedSymbolsStatus::Unavailable
    );
}

#[test]
fn path_only_input_reports_unavailable_symbols() {
    let root = fixture("rev1", &[]);
    let report = revision_bound_impact_report(
        root.path(),
        "rev1",
        "rev1",
        &["src/a.rs".into()],
        GraphImpactMode::Calls,
        8,
        &Empty,
    )
    .unwrap();
    assert_eq!(
        report.changed_symbols_status,
        GraphImpactChangedSymbolsStatus::Unavailable
    );
    assert!(report.changed_symbols.is_empty());
}

#[test]
fn file_without_units_and_truncation_are_partial() {
    let units = [unit("src/a.rs", "g", 10, 15)];
    let root = fixture("rev1", &units);
    let patch = format!(
        "{PATCH}diff --git a/doc/x.txt b/doc/x.txt\n--- a/doc/x.txt\n+++ b/doc/x.txt\n@@ -1 +1 @@\n-a\n+b\n"
    );
    let partial = report(root.path(), "rev1", &patch, 64);
    assert_eq!(
        partial.changed_symbols_status,
        GraphImpactChangedSymbolsStatus::Partial
    );
    assert_eq!(partial.changed_symbols.len(), 1);

    let many: Vec<GraphUnit> = (0..3)
        .map(|i| unit("src/a.rs", &format!("f{i}"), 10 + i, 10 + i))
        .collect();
    let root = fixture("rev1", &many);
    let patch = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -10,3 +10,3 @@\n-a\n-b\n-c\n+a\n+b\n+c\n";
    let report = report(root.path(), "rev1", patch, 2);
    assert!(report.changed_symbols_truncated);
    assert_eq!(report.changed_symbols.len(), 2);
    assert_eq!(
        report.changed_symbols_status,
        GraphImpactChangedSymbolsStatus::Partial
    );
}
