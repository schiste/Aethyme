//! Compacting and comparing text.

use super::*;

pub(super) fn source_scan_path(node: &StoredNode) -> Option<String> {
    match node {
        StoredNode::File(file) if is_scannable_source_file(file) => Some(file.path.clone()),
        StoredNode::Function(function) if is_php_source_path(function.file_path.as_str()) => {
            Some(function.file_path.to_string())
        }
        StoredNode::Class(class) if is_php_source_path(class.file_path.as_str()) => {
            Some(class.file_path.to_string())
        }
        _ => None,
    }
}

pub(super) fn docs_config_scan_path(node: &StoredNode) -> Option<String> {
    match node {
        StoredNode::Doc(doc) => Some(doc.path.clone()),
        StoredNode::Config(config) => Some(config.path.clone()),
        StoredNode::File(file) if matches!(file.role, FileRole::Doc | FileRole::Config) => {
            Some(file.path.clone())
        }
        _ => None,
    }
}

fn is_scannable_source_file(file: &FileNode) -> bool {
    matches!(file.role, FileRole::Source | FileRole::Test) && is_php_source_path(&file.path)
}

pub(super) fn is_php_source_path(path: &str) -> bool {
    has_extension(Path::new(path), SOURCE_EXTENSIONS)
}
