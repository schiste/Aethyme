//! Cache policies, package caches and roots.

use super::*;

impl PreparationRestore {
    pub(super) fn is_none(&self) -> bool {
        *self == Self::None
    }
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PreparationCachePolicy {
    WorktreeLocal,
    RepositoryShared,
}

/// A package-manager content or download cache that a preparation command may
/// explicitly route into the repository-shared preparation cache.
///
/// These names only expose broker-owned paths through `AETHYME_PREPARE_*`
/// variables. They do not set package-manager environment variables or rewrite
/// commands; the repository's command remains responsible for selecting the
/// path so caller settings keep their normal precedence.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum PreparationPackageCache {
    Pnpm,
    Npm,
    Uv,
    Pip,
}

impl PreparationPackageCache {
    /// Every manager, in declaration order.
    pub(super) const ALL: [Self; 4] = [Self::Pnpm, Self::Npm, Self::Uv, Self::Pip];

    pub(super) fn directory_name(self) -> &'static str {
        match self {
            Self::Pnpm => "pnpm-store",
            Self::Npm => "npm-cache",
            Self::Uv => "uv-cache",
            Self::Pip => "pip-cache",
        }
    }

    pub(super) fn environment_variable(self) -> &'static str {
        match self {
            Self::Pnpm => "AETHYME_PREPARE_PNPM_STORE_DIR",
            Self::Npm => "AETHYME_PREPARE_NPM_CACHE_DIR",
            Self::Uv => "AETHYME_PREPARE_UV_CACHE_DIR",
            Self::Pip => "AETHYME_PREPARE_PIP_CACHE_DIR",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SharedCacheRoot {
    /// The default: the host cache root when it shares the checkout's
    /// volume, otherwise the worktree-volume root, so package managers can
    /// clone or hard-link from the store instead of copying across volumes.
    /// An explicit operator root always wins.
    #[default]
    Auto,
    Host,
    WorktreeVolume,
}

/// `auto` serializes as `host`. The preparation digest hashes the parsed
/// configuration and has never keyed the cache location (an operator root
/// override moves it as well); omitting `root` used to serialize `host`, and
/// must keep every existing digest unchanged.
pub(super) fn serialize_shared_cache_root<S: serde::Serializer>(
    root: &SharedCacheRoot,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match root {
        SharedCacheRoot::Auto => SharedCacheRoot::Host.serialize(serializer),
        other => other.serialize(serializer),
    }
}
