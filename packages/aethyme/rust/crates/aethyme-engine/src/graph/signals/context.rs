//! Scores and levels.

use super::*;

impl RedbSignalContext {
    pub(super) fn area_id_for_target(&self, value: &str) -> Option<String> {
        self.files
            .iter()
            .find(|file| file.id == value)
            .and_then(|file| file.area_id.clone())
            .or_else(|| {
                self.functions
                    .iter()
                    .find(|function| function.id.as_str() == value)
                    .and_then(|function| function.area_id.as_ref().map(ToString::to_string))
            })
            .or_else(|| {
                self.classes
                    .iter()
                    .find(|class| class.id.as_str() == value)
                    .and_then(|class| class.area_id.as_ref().map(ToString::to_string))
            })
            .or_else(|| {
                self.configs
                    .iter()
                    .find(|config| config.id == value)
                    .and_then(|config| config.area_id.clone())
            })
            .or_else(|| {
                self.areas
                    .iter()
                    .find(|area| area.id == value)
                    .map(|area| area.id.clone())
            })
    }

    pub(super) fn display_for(&self, value: &str) -> String {
        self.files
            .iter()
            .find(|file| file.id == value)
            .map(|file| file.path.clone())
            .or_else(|| {
                self.functions
                    .iter()
                    .find(|function| function.id.as_str() == value)
                    .map(|function| function.name.to_string())
            })
            .or_else(|| {
                self.classes
                    .iter()
                    .find(|class| class.id.as_str() == value)
                    .map(|class| class.name.to_string())
            })
            .or_else(|| {
                self.configs
                    .iter()
                    .find(|config| config.id == value)
                    .map(|config| config.path.clone())
            })
            .or_else(|| {
                self.areas
                    .iter()
                    .find(|area| area.id == value)
                    .map(|area| area.name.clone())
            })
            .unwrap_or_else(|| value.to_string())
    }

    pub(super) fn config_path(&self, id: &str) -> Option<String> {
        self.configs
            .iter()
            .find(|config| config.id == id)
            .map(|config| config.path.clone())
    }
}
