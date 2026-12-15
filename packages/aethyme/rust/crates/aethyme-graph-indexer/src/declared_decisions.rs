//! Declared decision and deprecation records in Markdown front matter.
//!
//! ```yaml
//! ---
//! aethyme:
//!   decides:
//!     status: active
//!     targets: ["src/a.rs", "src/a.rs::Symbol"]
//!   deprecates:
//!     since: "0.9.0"
//!     targets: ["src/old.py::old_fn"]
//! ---
//! ```
//!
//! Only these keys produce edges. Prose that merely mentions a file or symbol
//! never does. Malformed declarations are dropped with a diagnostic.

use aethyme_graph_schema::{EdgeAttributes, Node, NodeId};

use crate::declared_records::{decides, deprecates};
use crate::declared_text::{flow_list, front_matter_lines, indent_of, scalar};
use crate::filesystem::IndexedFile;

/// One document's declarations, before targets are resolved.
pub(crate) struct DeclaredDecisions {
    pub path: String,
    pub doc: NodeId,
    pub records: Vec<DeclaredRecord>,
    pub diagnostics: Vec<String>,
}

pub(crate) struct DeclaredRecord {
    pub attributes: EdgeAttributes,
    pub targets: Vec<String>,
}

pub(crate) fn read(indexed: &IndexedFile, content: &str) -> Option<DeclaredDecisions> {
    if indexed.language.as_ref() != "markdown" {
        return None;
    }
    let Node::NonCodeFile(owner) = &indexed.top_node else {
        return None;
    };
    let lines = front_matter_lines(content)?;
    let start = lines
        .iter()
        .position(|line| line.trim_end() == "aethyme:")?;
    let body: Vec<&str> = lines[start + 1..]
        .iter()
        .copied()
        .take_while(|line| line.trim().is_empty() || indent_of(line) > 0)
        .collect();
    let mut declared = DeclaredDecisions {
        path: indexed.source_path.to_string(),
        doc: owner.id().clone(),
        records: Vec::new(),
        diagnostics: Vec::new(),
    };
    for (section, fields) in sections(&body) {
        let record = match section.as_str() {
            "decides" => decides(&fields),
            "deprecates" => deprecates(&fields),
            _ => continue,
        };
        match record {
            Ok(record) => declared.records.push(record),
            Err(message) => declared
                .diagnostics
                .push(format!("{}: {section}: {message}", declared.path)),
        }
    }
    Some(declared)
}

pub(crate) type Fields = Vec<(String, Vec<String>)>;

/// Split the `aethyme:` body into `(section, fields)`; a field's values are a
/// scalar, a flow list or a block list, all flattened to strings.
fn sections(body: &[&str]) -> Vec<(String, Fields)> {
    let mut out: Vec<(String, Fields)> = Vec::new();
    let mut section_indent = None;
    for line in body.iter().filter(|line| !line.trim().is_empty()) {
        let indent = indent_of(line);
        let text = line.trim();
        let level = *section_indent.get_or_insert(indent);
        if let Some(item) = text.strip_prefix("- ") {
            let value = scalar(item).unwrap_or_else(|| format!("\u{0}{item}"));
            if let Some((_, values)) = out.last_mut().and_then(|(_, fields)| fields.last_mut()) {
                values.push(value);
            }
        } else if let Some((key, value)) = text.split_once(':') {
            let key = key.trim().to_owned();
            if indent == level {
                out.push((key, Vec::new()));
            } else if let Some((_, fields)) = out.last_mut() {
                let value = value.trim();
                let values = match flow_list(value) {
                    Some(list) => list,
                    None if value.is_empty() => Vec::new(),
                    None => vec![scalar(value).unwrap_or_else(|| format!("\u{0}{value}"))],
                };
                fields.push((key, values));
            }
        }
    }
    out
}
