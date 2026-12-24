//! Who a promotion is attributed to.

use super::*;

/// The human this checkout belongs to, from `git config user.*`.
///
/// Read from the main root so the answer is the repository's configured
/// identity, not whatever a throwaway simulation worktree inherited.
pub fn configured_user(main_root: &Path) -> Option<Identity> {
    let repo = GitRepo::discover(main_root).ok()?;
    let name = repo.config_value("user.name")?;
    let email = repo.config_value("user.email")?;
    Some(Identity::new(name, email))
}

/// The agent identity supplied out-of-band, for callers that did not get
/// one from the session row.
pub fn agent_from_env() -> Option<Identity> {
    std::env::var(AGENT_ENV_VAR)
        .ok()
        .as_deref()
        .and_then(Identity::parse)
}

/// Assign credit for a promote commit.
///
/// `agent` is the session's recorded identity (`sessions.agent_identity`),
/// already parsed; `None` means the agent never identified itself.
///
/// Policy, in order:
/// 1. The human authors. With no `user.name`/`user.email` configured there
///    is no human to name, so the broker authors instead — a commit
///    attributed to the tool is honest, whereas one attributed to a
///    fabricated identity is not.
/// 2. The broker always commits.
/// 3. Agent and broker are credited as co-authors, skipping any identity
///    that is already the author so nobody is thanked for their own work.
pub fn for_promote(main_root: &Path, agent: Option<Identity>) -> Attribution {
    let broker = Identity::broker();
    let author = configured_user(main_root).unwrap_or_else(Identity::broker);

    let mut coauthors = Vec::new();
    for identity in agent.into_iter().chain(std::iter::once(broker.clone())) {
        if identity != author && !coauthors.contains(&identity) {
            coauthors.push(identity);
        }
    }

    Attribution {
        author,
        committer: broker,
        coauthors,
    }
}
