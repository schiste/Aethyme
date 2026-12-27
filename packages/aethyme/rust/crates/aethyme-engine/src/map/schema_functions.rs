//! Building the graph.

use super::*;

pub(super) fn function_from_schema_node(
    node: &Node,
    file: &FileNode,
    repo_name: &str,
    model_id_by_schema: &HashMap<String, String>,
) -> Option<(String, FunctionNode)> {
    match node {
        Node::Function(value) => Some((
            value.id().as_str().to_string(),
            function_node(
                repo_name,
                value.name(),
                value.signature(),
                value.source_range(),
                None,
                file,
            ),
        )),
        Node::Method(value) => Some((
            value.id().as_str().to_string(),
            function_node(
                repo_name,
                value.name(),
                value.signature(),
                value.source_range(),
                model_id_by_schema
                    .get(value.receiver_type().as_str())
                    .cloned()
                    .map(InternedStr::from),
                file,
            ),
        )),
        Node::Lambda(value) => Some((
            value.id().as_str().to_string(),
            function_node(
                repo_name,
                value.name(),
                value.signature(),
                value.source_range(),
                model_id_by_schema
                    .get(value.enclosing_callable_id().as_str())
                    .cloned()
                    .map(InternedStr::from),
                file,
            ),
        )),
        _ => None,
    }
}

fn function_node(
    repo_name: &str,
    name: &str,
    signature: &str,
    source_range: SourceRange,
    parent_class_id: Option<InternedStr>,
    file: &FileNode,
) -> FunctionNode {
    let file_path = InternedStr::from(file.path.clone());
    FunctionNode::new(
        repo_name,
        InternedStr::from(file.id.clone()),
        file_path,
        file.area_id.clone().map(InternedStr::from),
        parent_class_id,
        InternedStr::from(
            file.language
                .clone()
                .unwrap_or_else(|| "unknown".to_string()),
        ),
        InternedStr::from(name),
        source_range.start_line() as usize,
        InternedStr::from(signature),
    )
}
