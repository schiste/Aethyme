//! The repository node.

use serde::{Deserialize, Serialize};

use crate::{NodeId, NodeKind};

mod accessors;

/// The top of a repo's namespace. One per repo.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Repository {
    id: NodeId,
    name: Box<str>,
    root_path: Box<str>,
    /// VCS in use. Kept as a free-form string (rather than an enum)
    /// because the set of VCS systems is small and stable enough
    /// that introducing an enum here adds boilerplate without much
    /// type-safety benefit.
    vcs: Box<str>,
}

impl Repository {
    pub fn new(
        name: &str,
        root_path: &str,
        vcs: &str,
    ) -> Result<Self, RepositoryConstructionError> {
        if name.is_empty() {
            return Err(RepositoryConstructionError::EmptyName);
        }
        if root_path.is_empty() {
            return Err(RepositoryConstructionError::EmptyRootPath);
        }
        if vcs.is_empty() {
            return Err(RepositoryConstructionError::EmptyVcs);
        }
        let id = NodeId::new(NodeKind::Repository, name, "", "")
            .map_err(RepositoryConstructionError::Id)?;
        Ok(Repository {
            id,
            name: name.into(),
            root_path: root_path.into(),
            vcs: vcs.into(),
        })
    }

    pub fn id(&self) -> &NodeId {
        &self.id
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepositoryConstructionError {
    EmptyName,
    EmptyRootPath,
    EmptyVcs,
    Id(crate::NodeIdConstructionError),
}

impl std::fmt::Display for RepositoryConstructionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyName => f.write_str("Repository: name must not be empty"),
            Self::EmptyRootPath => f.write_str("Repository: root_path must not be empty"),
            Self::EmptyVcs => f.write_str("Repository: vcs must not be empty"),
            Self::Id(e) => write!(f, "Repository: ID construction failed: {e}"),
        }
    }
}

impl std::error::Error for RepositoryConstructionError {}
