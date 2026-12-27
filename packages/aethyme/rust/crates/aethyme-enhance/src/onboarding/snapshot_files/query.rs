//! Questions about the kinds and directories of the files.

use super::*;

impl OnboardingFileSnapshot {
    pub(in crate::onboarding) fn contains_kind(&self, path: &str, kind: &str) -> bool {
        match kind {
            "directory" => self.contains_directory(path),
            _ => self.contains_file(path),
        }
    }

    pub(in crate::onboarding) fn top_level_directories(&self) -> Vec<String> {
        let mut directories = self
            .paths
            .iter()
            .filter_map(|path| {
                path.split_once('/')
                    .map(|(directory, _)| directory.to_string())
            })
            .collect::<Vec<_>>();
        directories.sort();
        directories.dedup();
        directories
    }
}

pub(in crate::onboarding) fn parse_git_paths_z(output: &[u8]) -> Vec<String> {
    output
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect()
}
