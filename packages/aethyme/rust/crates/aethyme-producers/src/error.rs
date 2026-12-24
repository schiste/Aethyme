//! Why a producer fails.

/// Errors a producer can surface to its caller.
///
/// Concrete enum (not `Box<dyn Error>`) so callers can match on
/// known failure modes — particularly storage I/O versus payload
/// construction, which require different recovery (the former
/// usually means the on-disk graph is corrupt and the indexer
/// needs to re-run; the latter is a producer bug).
#[derive(Debug)]
pub enum ProducerError {
    /// The producer failed to read a needed fragment or overlay
    /// from the store. Treat as a corrupt-graph signal; rerun the
    /// indexer.
    Storage(aethyme_graph_storage::StoreLookupError),
    /// The producer attempted to construct an
    /// [`OverlayFragment`](aethyme_graph_storage::OverlayFragment)
    /// with an invalid `kind` or empty `producer_version`. This
    /// is a producer bug — fix the impl.
    Build(aethyme_graph_storage::OverlayBuildError),
    /// Producer-specific failure that doesn't fit either bucket
    /// above. Carry a string for diagnostics; structured cases
    /// can be promoted to their own variants as patterns emerge.
    Other(String),
}

impl std::fmt::Display for ProducerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Storage(e) => write!(f, "producer storage read failed: {e}"),
            Self::Build(e) => write!(f, "producer overlay construction failed: {e}"),
            Self::Other(msg) => write!(f, "producer failed: {msg}"),
        }
    }
}

impl std::error::Error for ProducerError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Storage(e) => Some(e),
            Self::Build(e) => Some(e),
            Self::Other(_) => None,
        }
    }
}

impl From<aethyme_graph_storage::StoreLookupError> for ProducerError {
    fn from(e: aethyme_graph_storage::StoreLookupError) -> Self {
        Self::Storage(e)
    }
}

impl From<aethyme_graph_storage::OverlayBuildError> for ProducerError {
    fn from(e: aethyme_graph_storage::OverlayBuildError) -> Self {
        Self::Build(e)
    }
}
