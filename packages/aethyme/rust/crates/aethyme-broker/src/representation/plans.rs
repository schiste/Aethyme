//! Subjects and the plan digest.

use super::*;

pub(super) fn subject(repo: &GitRepo, commit: &str) -> String {
    repo.commit_message(commit)
        .map(|message| message.lines().next().unwrap_or_default().to_string())
        .unwrap_or_default()
}

pub(super) fn short(sha: &str) -> &str {
    &sha[..12.min(sha.len())]
}

/// Digest over what a recording would assert, so the apply step is bound to the
/// plan that was reviewed. Covers the session identity, the exact head being
/// represented, and the representing commit — changing any of them invalidates
/// the confirmation.
pub fn plan_digest(session_id: i64, head: &str, representing: Option<&str>) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"representation-v1\n");
    hasher.update(session_id.to_string().as_bytes());
    hasher.update(b"\n");
    hasher.update(head.as_bytes());
    hasher.update(b"\n");
    hasher.update(representing.unwrap_or("none").as_bytes());
    hasher.update(b"\n");
    format!("{:x}", hasher.finalize())
}
