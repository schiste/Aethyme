//! Descendant selectors over the parsed tree.

use super::{Compound, Html, Node};

impl Html {
    /// Elements matching a descendant selector of compounds such as
    /// `tag#id.class[attr=value]`, in document order.
    pub(in crate::composition_fixtures) fn select(&self, selector: &str) -> Vec<usize> {
        let compounds: Vec<Compound> = selector.split_whitespace().map(Compound::parse).collect();
        let Some((last, outer)) = compounds.split_last() else {
            return Vec::new();
        };
        (1..self.nodes.len())
            .filter(|node| last.matches(&self.nodes[*node]) && self.ancestors_match(*node, outer))
            .collect()
    }

    fn ancestors_match(&self, node: usize, outer: &[Compound]) -> bool {
        let mut remaining = outer;
        for ancestor in self.ancestors(node) {
            let Some((last, rest)) = remaining.split_last() else {
                break;
            };
            if last.matches(&self.nodes[ancestor]) {
                remaining = rest;
            }
        }
        remaining.is_empty()
    }
}

impl Compound {
    fn parse(text: &str) -> Self {
        let mut compound = Self::default();
        let mut rest = text;
        let token_end = |rest: &str| rest.find(['#', '.', '[']).unwrap_or(rest.len());
        let end = token_end(rest);
        if end > 0 {
            compound.tag = Some(rest[..end].to_owned());
        }
        rest = &rest[end..];
        while !rest.is_empty() {
            if let Some(after) = rest.strip_prefix('#') {
                let end = token_end(after);
                compound.id = Some(after[..end].to_owned());
                rest = &after[end..];
            } else if let Some(after) = rest.strip_prefix('.') {
                let end = token_end(after);
                compound.classes.push(after[..end].to_owned());
                rest = &after[end..];
            } else if let Some(after) = rest.strip_prefix('[') {
                let end = after
                    .find(']')
                    .unwrap_or_else(|| panic!("selector {text:?}: unterminated ["));
                let (name, value) = after[..end]
                    .split_once('=')
                    .unwrap_or_else(|| panic!("selector {text:?}: [name=value]"));
                compound
                    .attrs
                    .push((name.to_owned(), value.trim_matches('"').to_owned()));
                rest = &after[end + 1..];
            } else {
                panic!("selector {text:?}: unexpected {rest:?}");
            }
        }
        compound
    }

    fn matches(&self, node: &Node) -> bool {
        self.tag.as_ref().is_none_or(|tag| *tag == node.tag)
            && self
                .id
                .as_ref()
                .is_none_or(|id| node.attr("id") == Some(id))
            && self.classes.iter().all(|class| {
                node.attr("class")
                    .is_some_and(|classes| classes.split_whitespace().any(|c| c == class))
            })
            && self
                .attrs
                .iter()
                .all(|(name, value)| node.attr(name) == Some(value))
    }
}
