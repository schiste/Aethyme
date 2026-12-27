//! Normalising root paths.

use super::*;

#[cfg(test)]
mod tests;

pub(crate) fn classify_exposure(
    function: &crate::model::function::FunctionNode,
    include_methods: bool,
) -> Option<ExposureKind> {
    let method_like = looks_like_method(function);

    if function.parent_class_id.is_none() && !method_like {
        if function.name.starts_with('_') {
            return None;
        }
        return Some(ExposureKind::ExportedTopLevel);
    }

    if !include_methods {
        return None;
    }

    let signature = function.signature.trim_start();
    if signature.starts_with("public ") {
        return Some(ExposureKind::PublicMethod);
    }
    if matches!(
        function.language.as_str(),
        "python" | "javascript" | "typescript"
    ) && !function.name.starts_with('_')
    {
        return Some(ExposureKind::PublicMethod);
    }
    None
}

fn looks_like_method(function: &crate::model::function::FunctionNode) -> bool {
    if function.parent_class_id.is_some() {
        return true;
    }

    let signature = function.signature.trim_start();
    let lower = signature.to_ascii_lowercase();

    if lower.starts_with("public ")
        || lower.starts_with("private ")
        || lower.starts_with("protected ")
        || lower.starts_with("internal ")
    {
        return true;
    }

    match function.language.as_str() {
        "python" => {
            let self_sig = format!("def {}(self", function.name);
            let cls_sig = format!("def {}(cls", function.name);
            signature.starts_with(&self_sig) || signature.starts_with(&cls_sig)
        }
        "rust" => {
            let self_sig = format!("fn {}(&self", function.name);
            let mut_self_sig = format!("fn {}(&mut self", function.name);
            let owned_self_sig = format!("fn {}(self", function.name);
            signature.starts_with(&self_sig)
                || signature.starts_with(&mut_self_sig)
                || signature.starts_with(&owned_self_sig)
        }
        "javascript" | "typescript" => {
            if lower.starts_with("function ")
                || lower.starts_with("export function ")
                || lower.starts_with("export async function ")
                || lower.starts_with("async function ")
                || signature.contains("=>")
            {
                return false;
            }
            signature.contains('(')
        }
        _ => false,
    }
}

pub(super) fn source_code_path_for_id(map: &RepositoryMap, value: &str) -> Option<String> {
    if let Some(function) = map.functions.iter().find(|function| function.id == value) {
        return Some(function.file_path.to_string());
    }
    if let Some(class) = map.classes.iter().find(|class| class.id == value) {
        return Some(class.file_path.to_string());
    }
    if let Some(file) = map.files.iter().find(|file| file.id == value)
        && matches!(file.role, FileRole::Source | FileRole::Test)
    {
        return Some(file.path.clone());
    }
    None
}

pub(super) fn docs_config_reference_for_id(
    map: &RepositoryMap,
    value: &str,
) -> Option<(String, String)> {
    if let Some(doc) = map.docs.iter().find(|doc| doc.id == value) {
        return Some((format!("doc:{}", doc.path), doc.path.clone()));
    }
    if let Some(config) = map.configs.iter().find(|config| config.id == value) {
        return Some((format!("config:{}", config.path), config.path.clone()));
    }
    if let Some(file) = map.files.iter().find(|file| file.id == value) {
        return match file.role {
            FileRole::Doc => Some((format!("doc:{}", file.path), file.path.clone())),
            FileRole::Config => Some((format!("config:{}", file.path), file.path.clone())),
            _ => None,
        };
    }
    None
}
