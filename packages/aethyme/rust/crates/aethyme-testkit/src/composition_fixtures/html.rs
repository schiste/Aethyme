//! A minimal HTML model for the oracle. Shares nothing with any composer.

/// Just enough HTML for the fixtures: elements with double-quoted
/// attributes, text, comments and void elements. Anything else is an error,
/// so a mangled merge fails loudly rather than parsing leniently.
pub(super) struct Html {
    /// Node 0 is a synthetic root.
    pub(super) nodes: Vec<Node>,
}

pub(super) struct Node {
    pub(super) tag: String,
    pub(super) attrs: Vec<(String, String)>,
    parent: Option<usize>,
    children: Vec<Child>,
}

enum Child {
    Element(usize),
    Text(String),
}

impl Node {
    pub(super) fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

mod parse;
mod query;
mod select;

const VOID: &[&str] = &["input", "br", "img", "meta", "link", "hr"];

#[derive(Default)]
struct Compound {
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
    attrs: Vec<(String, String)>,
}
