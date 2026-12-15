//! `Decides` / `Deprecates` edges come only from declared front matter.

use std::path::Path;

use aethyme_graph_indexer::pipeline::IndexRepoSummary;
use aethyme_graph_indexer::{IndexerContext, WalkOptions, index_repo_to_disk};
use aethyme_graph_schema::{DecisionStatus, Edge, EdgeAttributes, EdgeKind, Node};
use aethyme_graph_storage::read_fragment_bytes;

const CODE: &str =
    "def old_fn():\n    return 1\n\ndef new_fn():\n    return 2\n\ndef dup():\n    return 3\n";
const OTHER: &str = "def dup():\n    return 4\n";

fn index(files: &[(&str, &str)]) -> (IndexRepoSummary, Vec<aethyme_graph_storage::Fragment>) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for (path, body) in files
        .iter()
        .chain(&[("src/a.py", CODE), ("src/b.py", OTHER)])
    {
        let full = root.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, body).unwrap();
    }
    let context = IndexerContext::new("decisions", Path::new(root), "0.1.0").unwrap();
    let summary = index_repo_to_disk(&context, &WalkOptions::default()).unwrap();
    let fragments = summary
        .fragments_written
        .iter()
        .map(|path| read_fragment_bytes(&std::fs::read(path).unwrap()).unwrap())
        .collect();
    (summary, fragments)
}

fn declared(fragments: &[aethyme_graph_storage::Fragment], kind: EdgeKind) -> Vec<Edge> {
    fragments
        .iter()
        .flat_map(|f| f.edges().iter().cloned())
        .filter(|edge| edge.kind() == kind)
        .collect()
}

fn dst_names(fragments: &[aethyme_graph_storage::Fragment], edges: &[Edge]) -> Vec<String> {
    let mut names: Vec<String> = edges
        .iter()
        .map(|edge| {
            let node = fragments
                .iter()
                .flat_map(|f| f.nodes())
                .find(|node| node.id() == edge.dst_id())
                .expect("edge target is a persisted node");
            match node {
                Node::File(_) | Node::NonCodeFile(_) => format!("{:?}", node.kind()),
                _ => node.name().unwrap().to_owned(),
            }
        })
        .collect();
    names.sort();
    names
}

fn doc(body: &str) -> String {
    format!("---\ntitle: ADR\naethyme:\n{body}---\n\n# Decision\n\nProse.\n")
}

#[test]
fn decides_maps_each_status_and_targets_files_and_symbols() {
    for (word, status) in [
        ("active", DecisionStatus::Active),
        ("superseded", DecisionStatus::Superseded),
        ("rejected", DecisionStatus::Rejected),
    ] {
        let body = format!(
            "  decides:\n    status: {word}\n    targets: [ \"src/a.py\", \"src/a.py::new_fn\" ]\n"
        );
        let (summary, fragments) = index(&[("docs/adr.md", &doc(&body))]);
        let edges = declared(&fragments, EdgeKind::Decides);
        assert_eq!(edges.len(), 2, "{word}");
        assert!(edges.iter().all(|edge| matches!(
            edge.attributes(),
            EdgeAttributes::Decides { decision_status } if *decision_status == status
        )));
        assert_eq!(dst_names(&fragments, &edges), ["File", "new_fn"]);
        assert_eq!(summary.observability.decision_edges, 2);
        assert_eq!(summary.observability.unresolved_decision_targets, 0);
    }
}

#[test]
fn deprecates_records_since_when_present_and_none_when_absent() {
    let with = doc("  deprecates:\n    since: \"0.9.0\"\n    targets:\n      - src/a.py::old_fn\n");
    let without = doc("  deprecates:\n    targets: [\"src/a.py::old_fn\"]\n");
    let (summary, fragments) = index(&[("docs/with.md", &with), ("docs/without.md", &without)]);
    let edges = declared(&fragments, EdgeKind::Deprecates);
    let mut since: Vec<Option<String>> = edges
        .iter()
        .map(|edge| match edge.attributes() {
            EdgeAttributes::Deprecates { since_version } => {
                since_version.as_ref().map(|v| v.to_string())
            }
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    since.sort();
    assert_eq!(since, [None, Some("0.9.0".to_owned())]);
    assert_eq!(dst_names(&fragments, &edges), ["old_fn", "old_fn"]);
    assert_eq!(summary.observability.deprecation_edges, 2);
}

#[test]
fn unresolved_targets_emit_no_edge_and_a_diagnostic() {
    let body = "  decides:\n    status: active\n    targets: [\"src/missing.py\", \"src/a.py::nope\", \"src/a.py::dup\", \"../etc/passwd\", \"/abs.py\", \"src/b.py::dup\"]\n";
    let (summary, fragments) = index(&[("docs/adr.md", &doc(body))]);
    let edges = declared(&fragments, EdgeKind::Decides);
    // `dup` is declared in both files; each target is scoped by its file.
    assert_eq!(dst_names(&fragments, &edges), ["dup", "dup"]);
    assert_eq!(summary.observability.unresolved_decision_targets, 4);
    let diagnostics = &summary.observability.declaration_diagnostics;
    assert_eq!(diagnostics.len(), 4, "{diagnostics:?}");
    assert!(diagnostics.iter().any(|d| d.contains("src/missing.py")));
}

#[test]
fn malformed_front_matter_is_ignored_with_a_diagnostic() {
    let cases = [
        "  decides:\n    status: maybe\n    targets: [\"src/a.py\"]\n",
        "  decides:\n    targets: [\"src/a.py\"]\n",
        "  decides:\n    status: active\n    targets: [\"src/a.py\"\n",
        "  decides:\n    status: active\n    targets: []\n",
        "  deprecates:\n    since: \"0.9\n    targets: [\"src/a.py\"]\n",
    ];
    for body in cases {
        let (summary, fragments) = index(&[("docs/adr.md", &doc(body))]);
        assert!(declared(&fragments, EdgeKind::Decides).is_empty(), "{body}");
        assert!(
            declared(&fragments, EdgeKind::Deprecates).is_empty(),
            "{body}"
        );
        assert_eq!(
            summary.observability.declaration_diagnostics.len(),
            1,
            "{body}"
        );
    }
    // Unterminated front matter and a non-mapping `aethyme:` never fail the index.
    index(&[("docs/open.md", "---\naethyme:\n  decides:\n")]);
    index(&[("docs/flat.md", "---\naethyme: yes\n---\n# T\n")]);
}

#[test]
fn plain_mentions_and_other_front_matter_produce_no_edges() {
    let prose = "# Notes\n\nWe decided to keep `new_fn` in src/a.py and deprecate `old_fn`.\n\nSee [a](src/a.py#new_fn).\n";
    let other = "---\ndecides: active\ndeprecates: src/a.py\ntargets: [\"src/a.py\"]\n---\n# T\n";
    let (summary, fragments) = index(&[("docs/prose.md", prose), ("docs/other.md", other)]);
    assert!(declared(&fragments, EdgeKind::Decides).is_empty());
    assert!(declared(&fragments, EdgeKind::Deprecates).is_empty());
    assert_eq!(summary.observability.declaration_diagnostics.len(), 0);
}
