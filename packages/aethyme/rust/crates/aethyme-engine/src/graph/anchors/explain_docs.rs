//! Area and configuration anchors for explaining a repository.

use super::*;

pub(super) fn explain_repo_doc_anchors(map: &RepositoryMap, limit: usize) -> Vec<Anchor> {
    let mut docs: Vec<(i32, Anchor)> = map
        .docs
        .iter()
        .filter(|doc| !doc.path.eq_ignore_ascii_case("README.md") && doc.doc_type != "readme")
        .map(|doc| {
            let lower = doc.path.to_ascii_lowercase();
            let mut score = match doc.doc_type.as_str() {
                "architecture" => 10,
                "guide" => 6,
                _ => 4,
            };
            if lower.contains("documentation/") || lower.contains("docs/") {
                score += 2;
            }
            (
                score,
                Anchor::new(
                    AnchorKind::File,
                    &doc.path,
                    Some(&doc.path),
                    format!("{} document", doc.doc_type),
                ),
            )
        })
        .collect();
    docs.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then_with(|| left.1.id.cmp(&right.1.id))
    });
    docs.truncate(limit);
    docs.into_iter().map(|(_, anchor)| anchor).collect()
}

pub(super) fn explain_repo_doc_anchors_redb(overview: &OverviewV2, limit: usize) -> Vec<Anchor> {
    let mut docs: Vec<(i32, Anchor)> = overview
        .docs
        .iter()
        .filter(|doc| !doc.path.eq_ignore_ascii_case("README.md") && doc.doc_type != "readme")
        .map(|doc| {
            let lower = doc.path.to_ascii_lowercase();
            let mut score = match doc.doc_type.as_str() {
                "architecture" => 10,
                "guide" => 6,
                _ => 4,
            };
            if lower.contains("documentation/") || lower.contains("docs/") {
                score += 2;
            }
            (
                score,
                Anchor::new(
                    AnchorKind::File,
                    &doc.path,
                    Some(&doc.path),
                    format!("{} document", doc.doc_type),
                ),
            )
        })
        .collect();
    docs.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then_with(|| left.1.id.cmp(&right.1.id))
    });
    docs.truncate(limit);
    docs.into_iter().map(|(_, anchor)| anchor).collect()
}

pub(super) fn explain_repo_entrypoint_anchors(map: &RepositoryMap, limit: usize) -> Vec<Anchor> {
    let mut anchors = Vec::new();
    for function in &map.functions {
        let lower = function.file_path.to_ascii_lowercase();
        let score = if function.name == "main" {
            10
        } else if lower.ends_with("lib.rs")
            || lower.ends_with("main.rs")
            || lower.ends_with("main.py")
            || lower.ends_with("app.py")
            || lower.ends_with("cli.py")
            || lower.ends_with("index.ts")
            || lower.ends_with("main.ts")
        {
            7
        } else {
            continue;
        };
        anchors.push((
            score,
            Anchor::new(
                AnchorKind::File,
                &function.file_path,
                Some(&function.file_path),
                "likely entrypoint",
            ),
        ));
    }
    anchors.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then_with(|| left.1.id.cmp(&right.1.id))
    });
    anchors.truncate(limit);
    anchors.into_iter().map(|(_, anchor)| anchor).collect()
}

pub(super) fn explain_repo_entrypoint_anchors_redb(
    overview: &OverviewV2,
    limit: usize,
) -> Vec<Anchor> {
    let mut anchors = Vec::new();
    for function in &overview.functions {
        let lower = function.file_path.to_ascii_lowercase();
        let score = if function.name.as_str() == "main" {
            10
        } else if lower.ends_with("lib.rs")
            || lower.ends_with("main.rs")
            || lower.ends_with("main.py")
            || lower.ends_with("app.py")
            || lower.ends_with("cli.py")
            || lower.ends_with("index.ts")
            || lower.ends_with("main.ts")
        {
            7
        } else {
            continue;
        };
        anchors.push((
            score,
            Anchor::new(
                AnchorKind::File,
                function.file_path.to_string(),
                Some(function.file_path.to_string()),
                "likely entrypoint",
            ),
        ));
    }
    anchors.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then_with(|| left.1.id.cmp(&right.1.id))
    });
    anchors.truncate(limit);
    anchors.into_iter().map(|(_, anchor)| anchor).collect()
}
