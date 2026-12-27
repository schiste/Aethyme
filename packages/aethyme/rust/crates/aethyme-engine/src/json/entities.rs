//! Blast radius and activation.

use super::*;

pub(super) fn class(class: &ClassNode) -> String {
    format!(
        "{{\"id\":{},\"name\":{},\"qualified_name\":{},\"file_id\":{},\"file_path\":{},\"area_id\":{},\"language\":{},\"line\":{},\"signature\":{}}}",
        string(&class.id),
        string(&class.name),
        string(&class.qualified_name),
        string(&class.file_id),
        string(&class.file_path),
        class
            .area_id
            .as_deref()
            .map(string)
            .unwrap_or_else(|| "null".to_string()),
        string(&class.language),
        class.line,
        string(&class.signature)
    )
}

pub(super) fn function(function: &FunctionNode) -> String {
    format!(
        "{{\"id\":{},\"name\":{},\"qualified_name\":{},\"file_id\":{},\"file_path\":{},\"area_id\":{},\"parent_class_id\":{},\"language\":{},\"line\":{},\"signature\":{}}}",
        string(&function.id),
        string(&function.name),
        string(&function.qualified_name),
        string(&function.file_id),
        string(&function.file_path),
        function
            .area_id
            .as_deref()
            .map(string)
            .unwrap_or_else(|| "null".to_string()),
        function
            .parent_class_id
            .as_deref()
            .map(string)
            .unwrap_or_else(|| "null".to_string()),
        string(&function.language),
        function.line,
        string(&function.signature)
    )
}

pub(super) fn doc(doc: &DocNode) -> String {
    format!(
        "{{\"id\":{},\"file_id\":{},\"path\":{},\"title\":{},\"doc_type\":{},\"area_id\":{}}}",
        string(&doc.id),
        string(&doc.file_id),
        string(&doc.path),
        string(&doc.title),
        string(&doc.doc_type),
        doc.area_id
            .as_deref()
            .map(string)
            .unwrap_or_else(|| "null".to_string())
    )
}

pub(super) fn config(config: &ConfigNode) -> String {
    let value = config.value.as_ref().map_or_else(
        || "null".to_string(),
        |value| {
            format!(
                "{{\"config_path\":{},\"value_hash\":{},\"start_line\":{},\"end_line\":{}}}",
                string(&value.config_path),
                string(&value.value_hash),
                value.start_line,
                value.end_line,
            )
        },
    );
    format!(
        "{{\"id\":{},\"file_id\":{},\"path\":{},\"config_type\":{},\"area_id\":{},\"value\":{}}}",
        string(&config.id),
        string(&config.file_id),
        string(&config.path),
        string(&config.config_type),
        config
            .area_id
            .as_deref()
            .map(string)
            .unwrap_or_else(|| "null".to_string()),
        value,
    )
}
