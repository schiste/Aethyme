//! What a producer is given to read.

use aethyme_graph_storage::FragmentStore;

use crate::{ProducerCtx, ProducerError, RepoView};

impl<'a> ProducerCtx<'a> {
    /// Convenience constructor for store-only contexts (the
    /// determinism harness, producers that read fragments without
    /// needing repo-level context). `repo_view()` returns an error
    /// on the resulting context.
    pub fn new(store: &'a FragmentStore) -> Self {
        Self { store, repo: None }
    }

    /// Construct a context with both the store and a repo view.
    /// Used by structure-class producers (4.7.3+) that synthesize
    /// overlay payloads from the discovered repo snapshot.
    pub fn with_repo(store: &'a FragmentStore, repo: &'a dyn RepoView) -> Self {
        Self {
            store,
            repo: Some(repo),
        }
    }

    /// Borrow the repo view, or surface a typed error if this
    /// context was built without one. Producers that need the
    /// repo snapshot call this from the top of `produce()` and
    /// use the `?` operator — the error variant flags a wiring
    /// bug at the caller (someone passed a store-only context to
    /// a structure-class producer) rather than a producer-logic
    /// bug.
    pub fn repo_view(&self) -> Result<&dyn RepoView, ProducerError> {
        self.repo.ok_or_else(|| {
            ProducerError::Other(
                "ProducerCtx built without a RepoView — \
                 structure-class producers require with_repo()"
                    .to_string(),
            )
        })
    }
}
