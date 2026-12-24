use super::*;

/// How the door runs.
#[derive(Debug, Clone)]
pub struct FrontDoorConfig {
    pub address: IpAddr,
    /// 0 picks a free port (tests).
    pub port: u16,
    pub tokens: TokenStore,
    /// `<host state>/mcp`, for `events.jsonl` and the state file.
    pub mcp_directory: Option<PathBuf>,
    /// An idle stdio session is closed after this long.
    pub session_idle: Duration,
    /// An HTTP upstream with no request is stopped after this long.
    pub upstream_idle: Duration,
    /// Exit after this long with no request and no session (`None`: never).
    pub idle_exit: Option<Duration>,
    /// How long a resolved server is reused before the resolver is asked
    /// again (a changed configuration applies after this).
    pub resolve_ttl: Duration,
    /// How often idle sessions and upstreams are looked for.
    pub reap_every: Duration,
}

impl FrontDoorConfig {
    pub fn new(port: u16, tokens: TokenStore, mcp_directory: Option<PathBuf>) -> Self {
        Self {
            address: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port,
            tokens,
            mcp_directory,
            session_idle: Duration::from_secs(30 * 60),
            upstream_idle: Duration::from_secs(15 * 60),
            idle_exit: None,
            resolve_ttl: Duration::from_secs(10),
            reap_every: Duration::from_secs(15),
        }
    }
}
