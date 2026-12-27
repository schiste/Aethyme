//! Reading optional repository files.

use super::*;

pub(in crate::onboarding) fn read_text(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

pub(in crate::onboarding) fn load_json_file(path: &Path) -> Result<Value, String> {
    pyjson::loads(&read_text(path)?).map_err(|e| format!("{}: {e}", path.display()))
}
