//! Native evidence stays in the source checkout. No includes, templates or commands run.
use aethyme_graph_schema::{DocSection, NodeId, NodeKind, SourceRange};
use std::collections::{BTreeMap, BTreeSet};
mod sections;
mod tables;
pub use sections::{discover, index_sections};
#[cfg(test)]
mod tests;

#[derive(Debug)]
pub struct Item {
    pub kind: &'static str,
    pub id: String,
    pub title: String,
    pub path: String,
    pub anchor: String,
    pub start: u32,
    pub end: u32,
    pub historical: bool,
    pub owner: Option<String>,
    pub text: String,
    pub references: BTreeSet<String>,
    pub fields: BTreeMap<String, String>,
}

impl Item {
    pub fn section(&self, repo: &str) -> Option<DocSection> {
        let file = NodeId::new(NodeKind::NonCodeFile, repo, &self.path, "").ok()?;
        DocSection::new(
            repo,
            &self.path,
            &self.title,
            SourceRange::new(self.start, self.end).ok()?,
            file,
        )
        .ok()
    }
}

pub fn references(text: &str) -> BTreeSet<String> {
    text.split(|c: char| c.is_whitespace() || "()[]`\"'<>|,;".contains(c))
        .map(|w| w.trim_end_matches(['.', ':']))
        .filter(|w| {
            w.len() <= 256
                && !w.contains("://")
                && (w.contains('/')
                    || w.starts_with('#') && w.len() > 1
                    || [".md", ".rs", ".swift", ".ts", ".py", ".toml", ".json"]
                        .iter()
                        .any(|e| w.split('#').next().is_some_and(|p| p.ends_with(e))))
        })
        .map(str::to_owned)
        .collect()
}

fn kind(path: &str) -> &'static str {
    for (needle, label) in [
        ("adr", "decision"),
        ("rfc", "rfc"),
        ("spec", "specification"),
        ("tutorial", "tutorial"),
        ("how-to", "how_to"),
        ("explanation", "explanation"),
        ("reference", "reference"),
        ("help", "help"),
        ("registry", "registry"),
    ] {
        if path.contains(needle) {
            return label;
        }
    }
    if path.ends_with(".toml") || path.ends_with(".yaml") || path.ends_with(".json") {
        return "configuration";
    }
    "document"
}
pub mod history;
