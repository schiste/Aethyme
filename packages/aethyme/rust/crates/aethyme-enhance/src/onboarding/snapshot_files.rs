//! The files of an onboarding snapshot.

use super::*;

mod query;

pub(in crate::onboarding) use query::parse_git_paths_z;

pub(in crate::onboarding) struct OnboardingFileSnapshot {
    pub(in crate::onboarding) paths: HashSet<String>,
}

impl OnboardingFileSnapshot {
    pub(in crate::onboarding) fn discover(repo_path: &Path) -> Result<Self, String> {
        if let Some(output) = run_git_bytes(repo_path, &["ls-files", "--cached", "-z"]) {
            return Ok(Self {
                paths: parse_git_paths_z(&output).into_iter().collect(),
            });
        }
        if repo_path.join(".git").exists() {
            return Err("git ls-files failed while building onboarding surfaces".to_string());
        }

        let mut discovered = Vec::new();
        collect_recursive(repo_path, &mut discovered)?;
        let paths = discovered
            .into_iter()
            .filter(|path| path.is_file())
            .filter_map(|path| {
                path.strip_prefix(repo_path).ok().map(|relative| {
                    relative
                        .components()
                        .map(|component| component.as_os_str().to_string_lossy())
                        .collect::<Vec<_>>()
                        .join("/")
                })
            })
            .collect();
        Ok(Self { paths })
    }

    pub(in crate::onboarding) fn contains_file(&self, path: &str) -> bool {
        self.paths.contains(path)
    }

    pub(in crate::onboarding) fn sorted_paths(&self) -> Vec<String> {
        let mut paths = self.paths.iter().cloned().collect::<Vec<_>>();
        paths.sort();
        paths
    }

    pub(in crate::onboarding) fn contains_directory(&self, path: &str) -> bool {
        let prefix = format!("{path}/");
        self.paths
            .iter()
            .any(|candidate| candidate.starts_with(&prefix))
    }
}
