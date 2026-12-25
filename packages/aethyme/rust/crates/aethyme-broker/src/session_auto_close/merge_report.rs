//! Recording the merged pull requests of a session.

use super::*;

impl PullRequestMerges {
    /// A whitespace-free digest of every recorded pull request and its merge
    /// time: a change signal for memos that depend on them.
    pub(crate) fn fingerprint(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        for (repository, number, merged_at) in &self.links {
            hasher.update(format!("{repository}#{number}@{merged_at:?};").as_bytes());
        }
        let digest = hasher.finalize();
        digest
            .iter()
            .take(8)
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    pub(crate) fn to_json(&self) -> Value {
        Value::Array(
            self.links
                .iter()
                .map(|(repository, number, merged_at)| {
                    json!({
                        "repository": repository,
                        "number": number,
                        "merged_at": merged_at,
                    })
                })
                .collect(),
        )
    }
}
