//! What an outcome says, and how it serializes.

use super::*;

impl GraphIntegrityOutcome {
    pub fn verdict(&self) -> GraphIntegrityVerdict {
        self.status.verdict()
    }

    /// The advice a stale or unverifiable graph earns, or `None` when there is
    /// nothing to say. It never refuses anything (#280).
    pub fn advice(&self) -> Option<String> {
        match self.verdict() {
            GraphIntegrityVerdict::Disabled | GraphIntegrityVerdict::Fresh => None,
            GraphIntegrityVerdict::Stale if self.reason == ABSENT_GRAPH_REASON => Some(format!(
                "this repository declares committed graph fragments authoritative, but tree {} \
                 has none committed; this is advice and blocks nothing. Generate them with \
                 `aethyme graph refresh plan --repo .` and commit `.aethyme/graph/`, or set \
                 `[graph] authority = \"disabled\"` in `.aethyme/config.toml`",
                short_tree(&self.tree_hash)
            )),
            GraphIntegrityVerdict::Stale => Some(format!(
                "committed graph fragments are stale for tree {}; this is advice and blocks \
                 nothing. Refresh them with `aethyme graph refresh plan --repo .` and commit \
                 the generated diff",
                short_tree(&self.tree_hash)
            )),
            GraphIntegrityVerdict::Unknown => Some(format!(
                "graph integrity could not be verified for tree {} ({}); treat the committed \
                 graph as unverified. This is advice and blocks nothing",
                short_tree(&self.tree_hash),
                self.reason
            )),
        }
    }
}

fn short_tree(tree: &str) -> &str {
    if tree.is_empty() {
        "<unknown>"
    } else {
        tree.get(..12).unwrap_or(tree)
    }
}

impl serde::Serialize for GraphIntegrityOutcome {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let advice = self.advice();
        let fields = 7 + usize::from(self.engine_version.is_some()) + usize::from(advice.is_some());
        let mut state = serializer.serialize_struct("GraphIntegrityOutcome", fields)?;
        state.serialize_field("status", &self.status)?;
        state.serialize_field("verdict", &self.verdict())?;
        state.serialize_field("enforced", &self.enforced)?;
        state.serialize_field("tree_hash", &self.tree_hash)?;
        state.serialize_field("policy_digest", &self.policy_digest)?;
        if let Some(engine_version) = &self.engine_version {
            state.serialize_field("engine_version", engine_version)?;
        }
        state.serialize_field("changed_paths", &self.changed_paths)?;
        state.serialize_field("reason", &self.reason)?;
        if let Some(advice) = &advice {
            state.serialize_field("advice", advice)?;
        }
        state.end()
    }
}
