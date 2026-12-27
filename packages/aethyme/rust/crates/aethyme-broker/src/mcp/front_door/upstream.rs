use super::*;

// ---------------------------------------------------------------------------
// What the door serves

/// Where an HTTP upstream answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpstreamAddr {
    pub port: u16,
    pub path: String,
    /// Sent as `Authorization: Bearer` to the upstream, when it has one.
    pub bearer: Option<String>,
}

/// An HTTP MCP server the front door proxies to.
pub trait HttpUpstream: Send + Sync {
    /// The upstream's address, starting it first when it is not running.
    fn ensure_running(&self) -> Result<UpstreamAddr, String>;
    /// Stop it (idle, replaced or shutting down).
    fn stop(&self);
    fn running(&self) -> bool;
    /// Whether the upstream checks a token of its own.
    fn authenticated(&self) -> bool;
}

/// What `initialize` returned from a stdio upstream's hub connection.
pub struct StdioChannel {
    pub writer: Box<dyn Write + Send>,
    pub reader: Box<dyn BufRead + Send>,
}

/// A stdio server reached through the hub's multiplexer.
pub trait StdioConnector: Send + Sync {
    /// Attach to the server, send the client's `initialize` line and return
    /// the channel plus the reply line. `Err(reason)`: the server cannot be
    /// shared right now (hub refused, fell back, no answer).
    fn connect(&self, initialize: &[u8]) -> Result<(StdioChannel, Vec<u8>), String>;

    /// What `status` reports: `stdio` (one upstream shared through the hub)
    /// or `stdio_process` (one process per front-door session).
    fn kind(&self) -> &'static str {
        "stdio"
    }
}

/// How one server is reached.
#[derive(Clone)]
pub enum ServerLaunch {
    Stdio(Arc<dyn StdioConnector>),
    Http {
        /// Changes when the server's configuration does; the front door then
        /// stops the old upstream and uses the new one.
        identity: String,
        upstream: Arc<dyn HttpUpstream>,
    },
}

/// The only source of what the front door may run. Implementations load
/// trusted configuration; nothing a client sends reaches them except the
/// server's name.
pub trait TrustedServerResolver: Send + Sync {
    /// The names this resolver serves.
    fn names(&self) -> Vec<String>;
    /// `Ok(None)`: no such server. `Err(reason)`: it exists but cannot be
    /// served (a refused entry, an unresolvable executable).
    fn resolve(&self, name: &str) -> Result<Option<ServerLaunch>, String>;
}
