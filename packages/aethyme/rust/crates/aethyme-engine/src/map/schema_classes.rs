//! Building the graph.

use super::*;

pub(super) fn class_from_schema_node(
    node: &Node,
    file: &FileNode,
    repo_name: &str,
) -> Option<(String, ClassNode)> {
    match node {
        Node::Class(value) => Some((
            value.id().as_str().to_string(),
            class_node(repo_name, value.name(), value.source_range(), "class", file),
        )),
        Node::Struct(value) => Some((
            value.id().as_str().to_string(),
            class_node(
                repo_name,
                value.name(),
                value.source_range(),
                "struct",
                file,
            ),
        )),
        Node::Interface(value) => Some((
            value.id().as_str().to_string(),
            class_node(
                repo_name,
                value.name(),
                value.source_range(),
                "interface",
                file,
            ),
        )),
        Node::Trait(value) => Some((
            value.id().as_str().to_string(),
            class_node(repo_name, value.name(), value.source_range(), "trait", file),
        )),
        Node::Enum(value) => Some((
            value.id().as_str().to_string(),
            class_node(repo_name, value.name(), value.source_range(), "enum", file),
        )),
        Node::TypeAlias(value) => Some((
            value.id().as_str().to_string(),
            class_node(repo_name, value.name(), value.source_range(), "type", file),
        )),
        _ => None,
    }
}

fn class_node(
    repo_name: &str,
    name: &str,
    source_range: SourceRange,
    kind: &str,
    file: &FileNode,
) -> ClassNode {
    let file_path = InternedStr::from(file.path.clone());
    ClassNode::new(
        repo_name,
        InternedStr::from(file.id.clone()),
        file_path,
        file.area_id.clone().map(InternedStr::from),
        InternedStr::from(
            file.language
                .clone()
                .unwrap_or_else(|| "unknown".to_string()),
        ),
        InternedStr::from(name),
        source_range.start_line() as usize,
        InternedStr::from(format!("{kind} {name}")),
    )
}
