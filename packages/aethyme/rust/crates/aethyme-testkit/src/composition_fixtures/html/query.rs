//! Walking the parsed tree: ancestors and text.

use super::{Child, Html};

impl Html {
    pub(in crate::composition_fixtures) fn ancestors(
        &self,
        node: usize,
    ) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(self.nodes[node].parent, |node| self.nodes[*node].parent)
            .filter(|node| *node != 0)
    }

    /// Descendant text, whitespace-normalized.
    pub(in crate::composition_fixtures) fn text(&self, node: usize) -> String {
        fn collect(doc: &Html, node: usize, out: &mut String) {
            for child in &doc.nodes[node].children {
                match child {
                    Child::Text(text) => {
                        out.push(' ');
                        out.push_str(text);
                    }
                    Child::Element(child) => collect(doc, *child, out),
                }
            }
        }
        let mut out = String::new();
        collect(self, node, &mut out);
        out.split_whitespace().collect::<Vec<_>>().join(" ")
    }
}
