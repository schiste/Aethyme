use super::*;

// ---------------------------------------------------------------------------
// Stdio: through the hub

/// One hub attachment per HTTP session.
pub struct HubConnector {
    pub(super) plan: Plan,
    /// The trusted by-name route: with an installed, current launchd hub the
    /// front door names the server and the hub resolves trusted configuration
    /// itself, so no argv is passed.
    pub(super) route: hub_client::ByNameRoute,
    /// Where a session goes when the hub answers `fallback` (its per-version
    /// upstream cap, a restarting upstream): the server runs privately for
    /// that one HTTP session, as `aethyme mcp hub` clients run it privately,
    /// instead of the client getting a 503.
    pub(super) private: ProcessConnector,
}

impl HubConnector {
    pub(super) fn new(plan: Plan, log_directory: PathBuf) -> Self {
        let route = hub_client::ByNameRoute {
            name: plan.name.clone(),
            scope: plan.scope,
            repo_root: None,
            from_worktree: false,
        };
        let private = ProcessConnector::new(&plan, log_directory).capped(MAX_PRIVATE_FALLBACKS);
        Self {
            plan,
            route,
            private,
        }
    }
}

/// Why the hub did not serve a session.
pub(in super::super) enum HubFailure {
    /// The hub told this client to run the server privately.
    Fallback(String),
    /// The hub was unreachable, refused, or did not answer.
    Refused(String),
}

pub(super) type Connected = (StdioChannel, Vec<u8>);

/// How many private fallback processes one server may have at once.
pub(in super::super) const MAX_PRIVATE_FALLBACKS: usize = 8;
