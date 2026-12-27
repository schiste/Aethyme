//! Which files a pack carries, and how much of each.

use super::*;
use crate::model::scope::{ScopeItem, ScopeKind};

fn anchor(kind: AnchorKind, id: &str, file: Option<&str>) -> Anchor {
    Anchor::new(kind, id, file, "test")
}

#[test]
fn contents_follow_priority_and_respect_every_budget() {
    let dir = tempfile::tempdir().unwrap();
    for (name, body) in [
        ("a.rs", "a1\na2\na3\n"),
        ("b.rs", "b1\n"),
        ("c.rs", "c1\n"),
        ("empty.rs", ""),
        ("logo.png", "text in an image name\n"),
    ] {
        fs::write(dir.path().join(name), body).unwrap();
    }
    let anchors = [
        anchor(AnchorKind::Symbol, "fn:a", Some("a.rs")),
        anchor(AnchorKind::File, "logo.png", None),
        anchor(AnchorKind::File, "missing.rs", Some("a.rs")),
        anchor(AnchorKind::File, "empty.rs", None),
    ];
    let mut in_scope = ScopeBoundary::default();
    for file in ["a.rs", "b.rs"] {
        in_scope
            .files
            .push(ScopeItem::new(file, ScopeKind::File, "test"));
    }
    let snippets = ["b.rs", "c.rs"].map(|file| Snippet {
        file: file.to_string(),
        start_line: 1,
        end_line: 1,
        kind: "function".to_string(),
    });
    let read =
        |budget: &Budget| read_file_contents(dir.path(), &anchors, &in_scope, &snippets, budget);
    let budget = Budget {
        max_content_files: 10,
        max_lines_per_file: 2,
        content_budget: 1000,
        ..Default::default()
    };
    let contents = read(&budget);
    let summary: Vec<_> = contents
        .iter()
        .map(|c| {
            (
                c.path.as_str(),
                c.reason.as_str(),
                c.end_line,
                c.total_lines,
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            ("a.rs", "anchor_target", 2, 3),
            ("b.rs", "in_scope", 1, 1),
            ("c.rs", "snippet", 1, 1),
        ]
    );
    assert_eq!(contents[0].content, "a1\na2\n(truncated)");
    assert_eq!(contents[1].content, "b1\n");

    let one_file = Budget {
        max_content_files: 1,
        ..budget.clone()
    };
    assert_eq!(read(&one_file).len(), 1);
    // The first file alone is over the byte budget, so nothing is carried.
    let tiny = Budget {
        content_budget: 3,
        ..budget
    };
    assert!(read(&tiny).is_empty());
}
