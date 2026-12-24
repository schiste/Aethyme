//! Source text to the node list, strictly.

use super::{Child, Html, Node, VOID};

impl Html {
    pub(in crate::composition_fixtures) fn parse(source: &str) -> Result<Self, String> {
        let mut nodes = vec![Node {
            tag: String::new(),
            attrs: Vec::new(),
            parent: None,
            children: Vec::new(),
        }];
        let mut stack = vec![0];
        let mut rest = source;
        while !rest.is_empty() {
            let top = *stack.last().expect("root stays on the stack");
            if let Some(after) = rest.strip_prefix("<!--") {
                let end = after.find("-->").ok_or("unterminated comment")?;
                rest = &after[end + 3..];
            } else if let Some(after) = rest.strip_prefix("</") {
                let end = after.find('>').ok_or("unterminated end tag")?;
                let name = after[..end].trim();
                if stack.len() == 1 || nodes[top].tag != name {
                    return Err(format!("unexpected </{name}> (open: <{}>)", nodes[top].tag));
                }
                stack.pop();
                rest = &after[end + 1..];
            } else if let Some(after) = rest.strip_prefix('<') {
                let (node, self_closing, remaining) = Self::start_tag(after)?;
                let index = nodes.len();
                let void = VOID.contains(&node.0.as_str());
                nodes.push(Node {
                    tag: node.0,
                    attrs: node.1,
                    parent: Some(top),
                    children: Vec::new(),
                });
                nodes[top].children.push(Child::Element(index));
                if !self_closing && !void {
                    stack.push(index);
                }
                rest = remaining;
            } else {
                let end = rest.find('<').unwrap_or(rest.len());
                nodes[top]
                    .children
                    .push(Child::Text(rest[..end].to_owned()));
                rest = &rest[end..];
            }
        }
        if stack.len() != 1 {
            return Err(format!(
                "unclosed <{}>",
                nodes[*stack.last().expect("non-empty")].tag
            ));
        }
        Ok(Self { nodes })
    }

    #[allow(clippy::type_complexity)]
    fn start_tag(source: &str) -> Result<((String, Vec<(String, String)>), bool, &str), String> {
        let name_end = source
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
            .ok_or("unterminated start tag")?;
        if name_end == 0 {
            return Err("empty tag name".into());
        }
        let tag = source[..name_end].to_owned();
        let mut rest = &source[name_end..];
        let mut attrs: Vec<(String, String)> = Vec::new();
        loop {
            rest = rest.trim_start();
            if let Some(after) = rest.strip_prefix("/>") {
                return Ok(((tag, attrs), true, after));
            }
            if let Some(after) = rest.strip_prefix('>') {
                return Ok(((tag, attrs), false, after));
            }
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || "-_:".contains(c)))
                .ok_or("unterminated attribute")?;
            if end == 0 {
                return Err(format!(
                    "bad attribute in <{tag}> near {:?}",
                    &rest[..rest.len().min(12)]
                ));
            }
            let name = rest[..end].to_owned();
            rest = &rest[end..];
            let value = if let Some(after) = rest.strip_prefix("=\"") {
                let close = after.find('"').ok_or("unterminated attribute value")?;
                rest = &after[close + 1..];
                after[..close].to_owned()
            } else {
                String::new()
            };
            if attrs.iter().any(|(existing, _)| *existing == name) {
                return Err(format!("<{tag}> repeats attribute {name}"));
            }
            attrs.push((name, value));
        }
    }
}
