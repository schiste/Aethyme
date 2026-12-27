//! Symbols in the scope of a change.

use super::*;

pub(super) fn risk_matches_id(map: &RepositoryMap, scope: &str, target_id: &str) -> bool {
    if scope == target_id {
        return true;
    }
    if let Some(file) = map.files.iter().find(|file| file.id == target_id) {
        return file.path == scope;
    }
    if let Some(function) = map
        .functions
        .iter()
        .find(|function| function.id == target_id)
    {
        return function.file_path == scope;
    }
    if let Some(class) = map.classes.iter().find(|class| class.id == target_id) {
        return class.file_path == scope;
    }
    if let Some(doc) = map.docs.iter().find(|doc| doc.id == target_id) {
        return doc.path == scope;
    }
    if let Some(config) = map.configs.iter().find(|config| config.id == target_id) {
        return config.path == scope;
    }
    false
}

pub(super) fn risk_string(risk: &RiskFlag) -> String {
    format!("{} ({:?}): {}", risk.scope, risk.area, risk.reason)
}
