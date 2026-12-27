use super::*;

// --- JSON ------------------------------------------------------------------

pub(super) fn parse_json(text: &str) -> Result<Node, String> {
    let root = json_span::parse(text)?;
    if matches!(root.kind, Kind::Object(_)) {
        Ok(root)
    } else {
        Err("the top level is not an object".into())
    }
}

pub(super) fn is_multiline(text: &str, node: &Node) -> bool {
    text[node.start..node.end].contains('\n')
}

pub(super) fn pretty(value: &Value, multiline: bool, indent: &str) -> String {
    if !multiline {
        return value.to_string();
    }
    serde_json::to_string_pretty(value)
        .unwrap_or_default()
        .replace('\n', &format!("\n{indent}"))
}
