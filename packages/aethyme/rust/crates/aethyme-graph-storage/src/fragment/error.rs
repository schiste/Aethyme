//! Why a fragment cannot be built.

use aethyme_graph_schema::NodeId;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FragmentBuildError {
    /// `file_path` was empty.
    EmptyFilePath,
    /// Two nodes in the input had the same NodeId.
    DuplicateNodeId { id: NodeId },
    /// Two edges in the input had the same (src, dst, kind).
    /// Multi-edge collapsing should have happened upstream.
    DuplicateEdge { src: NodeId, dst: NodeId },
}

impl std::fmt::Display for FragmentBuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyFilePath => f.write_str("Fragment: file_path must not be empty"),
            Self::DuplicateNodeId { id } => write!(
                f,
                "Fragment: duplicate node id {:?}; each NodeId may \
                 appear at most once per fragment",
                id.as_str(),
            ),
            Self::DuplicateEdge { src, dst } => write!(
                f,
                "Fragment: duplicate edge ({:?} -> {:?}) of the same \
                 kind; multi-edges must be collapsed to one Edge with \
                 sites[] upstream",
                src.as_str(),
                dst.as_str(),
            ),
        }
    }
}

impl std::error::Error for FragmentBuildError {}
