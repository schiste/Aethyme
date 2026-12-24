//! What a manifest's file name says about its workspace.

use super::*;

impl WorkspaceManifestKind {
    pub(in crate::onboarding) fn from_path(path: &str) -> Option<Self> {
        match file_name(path) {
            "Cargo.toml" => Some(Self::Cargo),
            "pyproject.toml" => Some(Self::Python),
            "package.json" => Some(Self::Node),
            "pnpm-workspace.yaml" => Some(Self::Pnpm),
            "go.mod" => Some(Self::Go),
            "composer.json" => Some(Self::Composer),
            _ => None,
        }
    }

    pub(in crate::onboarding) fn as_str(self) -> &'static str {
        match self {
            Self::Cargo => "cargo",
            Self::Python => "python",
            Self::Node => "node",
            Self::Pnpm => "pnpm",
            Self::Go => "go",
            Self::Composer => "composer",
        }
    }

    pub(in crate::onboarding) fn package_manager(
        self,
        root: &str,
        paths: &HashSet<String>,
    ) -> &'static str {
        match self {
            Self::Cargo => "cargo",
            Self::Python => {
                if path_in_root(root, "uv.lock", paths) {
                    "uv"
                } else if path_in_root(root, "poetry.lock", paths) {
                    "poetry"
                } else {
                    "python"
                }
            }
            Self::Node | Self::Pnpm => {
                if path_in_root(root, "pnpm-lock.yaml", paths) {
                    "pnpm"
                } else if path_in_root(root, "yarn.lock", paths) {
                    "yarn"
                } else {
                    "npm"
                }
            }
            Self::Go => "go",
            Self::Composer => "composer",
        }
    }

    pub(in crate::onboarding) fn languages(
        self,
        root: &str,
        paths: &HashSet<String>,
    ) -> Vec<String> {
        match self {
            Self::Cargo => vec!["rust".into()],
            Self::Python => vec!["python".into()],
            Self::Node | Self::Pnpm => {
                let typescript = paths.iter().any(|path| {
                    is_within_root(path, root) && matches!(path_extension(path), Some("ts" | "tsx"))
                });
                let javascript = paths.iter().any(|path| {
                    is_within_root(path, root)
                        && matches!(path_extension(path), Some("js" | "jsx" | "mjs" | "cjs"))
                });
                if typescript {
                    vec!["typescript".into()]
                } else if javascript {
                    vec!["javascript".into()]
                } else {
                    Vec::new()
                }
            }
            Self::Go => vec!["go".into()],
            Self::Composer => vec!["php".into()],
        }
    }
}
