//! Blast radius and activation.

use super::*;

pub(super) fn area(area: &AreaNode) -> String {
    format!(
        "{{\"id\":{},\"name\":{},\"path_prefix\":{},\"inferred\":{}}}",
        string(&area.id),
        string(&area.name),
        string(&area.path_prefix),
        if area.inferred { "true" } else { "false" },
    )
}

pub(super) fn directory(directory: &DirectoryNode) -> String {
    format!(
        "{{\"id\":{},\"path\":{},\"name\":{},\"area_id\":{}}}",
        string(&directory.id),
        string(&directory.path),
        string(&directory.name),
        directory
            .area_id
            .as_deref()
            .map(string)
            .unwrap_or_else(|| "null".to_string())
    )
}

pub(super) fn file(file: &FileNode) -> String {
    format!(
        "{{\"id\":{},\"path\":{},\"name\":{},\"language\":{},\"role\":{},\"line_count\":{},\"size_bytes\":{},\"generated\":{},\"area_id\":{}}}",
        string(&file.id),
        string(&file.path),
        string(&file.name),
        file.language
            .as_deref()
            .map(string)
            .unwrap_or_else(|| "null".to_string()),
        string(file_role(&file.role)),
        file.line_count,
        file.size_bytes,
        if file.generated { "true" } else { "false" },
        file.area_id
            .as_deref()
            .map(string)
            .unwrap_or_else(|| "null".to_string())
    )
}
