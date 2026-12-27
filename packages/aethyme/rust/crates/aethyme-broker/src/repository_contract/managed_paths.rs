//! The deployment mode and the paths Aethyme manages.

use super::*;

impl RepositoryDeploymentMode {
    pub fn marker_path(self) -> &'static str {
        match self {
            Self::Canonical => CANONICAL_REPOSITORY_MARKER_PATH,
            Self::LocalOnly => LOCAL_REPOSITORY_MARKER_PATH,
        }
    }
}

pub fn detect_repository_mode(repo: &Path) -> RepositoryDeploymentMode {
    if repo.join(LOCAL_REPOSITORY_MARKER_PATH).is_file()
        || repo
            .join(aethyme_enhance::local::LOCAL_MARKER_PATH)
            .is_file()
    {
        RepositoryDeploymentMode::LocalOnly
    } else {
        RepositoryDeploymentMode::Canonical
    }
}

pub fn repository_managed_paths(mode: RepositoryDeploymentMode) -> Vec<String> {
    let mut paths = BTreeSet::new();
    paths.extend([
        ".aethyme/config.toml".into(),
        crate::gates::GATES_CONFIG_RELPATH.into(),
        mode.marker_path().into(),
    ]);
    match mode {
        RepositoryDeploymentMode::Canonical => {
            paths.insert(".gitignore".into());
            paths.insert("AGENTS.md".into());
            paths.insert("CLAUDE.md".into());
            paths.extend(
                aethyme_enhance::deploy::TARGETS
                    .iter()
                    .map(|(path, _)| (*path).into()),
            );
        }
        RepositoryDeploymentMode::LocalOnly => {
            paths.insert(aethyme_enhance::local::LOCAL_MARKER_PATH.into());
            paths.insert(aethyme_enhance::local::LOCAL_POLICY_PATH.into());
            paths.extend(
                aethyme_enhance::deploy::TARGETS
                    .iter()
                    .filter(|(path, _)| *path != "CLAUDE.md")
                    .map(|(path, _)| (*path).into()),
            );
        }
    }
    paths.insert(aethyme_enhance::deploy::SETTINGS_FILE.into());
    paths.extend([
        aethyme_enhance::AGENTS_OVERRIDE_PATH.into(),
        aethyme_enhance::onboarding::ONBOARDING_JSON_PATH.into(),
        aethyme_enhance::onboarding::ACT_STARTER_JSON_PATH.into(),
        aethyme_enhance::onboarding::ONBOARDING_CLAUDE_PATH.into(),
        aethyme_enhance::onboarding::ONBOARDING_CODEX_PATH.into(),
        aethyme_enhance::onboarding::ACT_CLAUDE_PATH.into(),
        aethyme_enhance::onboarding::ACT_CODEX_PATH.into(),
    ]);
    paths.into_iter().collect()
}
