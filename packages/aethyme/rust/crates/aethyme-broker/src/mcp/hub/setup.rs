use super::*;

/// The build this hub serves; clients of another build never attach.
pub fn build_identity() -> String {
    aethyme_engine::daemon::runtime_build_identity()
}

pub(super) fn build_tag() -> String {
    let digest = format!("{:x}", Sha256::digest(build_identity().as_bytes()));
    digest[..12].to_string()
}

/// The hub's files in its private directory, named for this build.
#[derive(Debug, Clone)]
pub struct HubPaths {
    pub directory: PathBuf,
    pub socket: PathBuf,
    pub lock: PathBuf,
    pub startup_lock: PathBuf,
    pub log: PathBuf,
    pub pid: PathBuf,
}

impl HubPaths {
    pub fn new(directory: &Path) -> Self {
        let tag = build_tag();
        Self {
            directory: directory.to_path_buf(),
            socket: directory.join(format!("h-{tag}.sock")),
            lock: directory.join(format!("h-{tag}.lock")),
            startup_lock: directory.join(format!("h-{tag}.start")),
            log: directory.join(format!("h-{tag}.log")),
            pid: directory.join(format!("h-{tag}.pid")),
        }
    }
}

/// How one hub behaves. Tests shorten the timings and limits here, never
/// through the environment.
#[derive(Debug, Clone)]
pub struct HubConfig {
    pub paths: HubPaths,
    /// Where audit events go (`<host state>/mcp`).
    pub events_dir: Option<PathBuf>,
    pub idle_timeout: Duration,
    /// How long the hub lives without upstreams once something attached.
    pub empty_grace: Duration,
    /// How long a fresh hub waits for its first attach.
    pub startup_grace: Duration,
    /// How often an idle hub looks for its socket: one that is gone (its
    /// state directory was deleted, or the socket replaced) can never be
    /// reached again, so the hub stops its upstreams and exits.
    pub state_check_every: Duration,
    /// Run the argv, cwd and environment an attaching client sends. A hub
    /// that runs outside every agent's sandbox (the launchd agent) sets this
    /// false and refuses every attach: a sandboxed client could otherwise
    /// have it run any command with the user's full privileges.
    pub accept_client_commands: bool,
    /// Who may attach: when set, the peer of every connection is checked the
    /// moment it is accepted (before its hello is read) and an attach from a
    /// peer that is not this user's, or is sandboxed, or cannot be
    /// identified, is refused. A hub that runs outside every sandbox (the
    /// launchd agent, or any hub started unsandboxed) sets it: it must not
    /// serve a sandboxed process the way it serves the user's own agents.
    pub peers: Option<Arc<dyn PeerInspector>>,
    /// Resolve trusted configuration by name (`attach_by_name`) for peers
    /// that pass the peer check. `None`: such attaches are refused
    /// (`by_name_unsupported`).
    pub trusted: Option<TrustedAttach>,
    pub initial_backoff: Duration,
    pub max_backoff: Duration,
    pub init_timeout: Duration,
    pub max_connections: usize,
    /// Per-client outgoing queue, by messages and by bytes.
    pub client_queue: usize,
    pub client_queue_bytes: usize,
    /// Per-upstream input queue, by messages and by bytes.
    pub upstream_queue: usize,
    pub upstream_queue_bytes: usize,
    /// Requests in flight per client, and per upstream; over either, the
    /// request gets a retryable error.
    pub per_client_in_flight: usize,
    pub global_in_flight: usize,
    /// Register each upstream as a host resource lease held by the hub; when
    /// registration fails the key is not shared.
    pub register_leases: bool,
    /// Handle SIGTERM, SIGINT and SIGHUP by stopping every upstream (only for
    /// a hub that owns its process).
    pub handle_signals: bool,
    /// Tests: run HTTP upstreams on this port instead of a leased one.
    pub http_port: Option<u16>,
    /// How many upstream processes one server may have at once, one per MCP
    /// protocol version its clients ask for (the first plus the splits). A
    /// client past the cap falls back to a private server.
    pub max_protocol_upstreams: usize,
}

impl HubConfig {
    /// The production settings for a hub in `directory`.
    pub fn production(directory: &Path) -> Self {
        Self {
            paths: HubPaths::new(directory),
            events_dir: directory.parent().map(Path::to_path_buf),
            idle_timeout: Duration::from_secs(600),
            empty_grace: Duration::from_secs(60),
            startup_grace: Duration::from_secs(60),
            state_check_every: Duration::from_secs(10),
            accept_client_commands: true,
            peers: None,
            trusted: None,
            initial_backoff: Duration::from_secs(1),
            max_backoff: Duration::from_secs(60),
            init_timeout: Duration::from_secs(30),
            max_connections: 256,
            client_queue: 256,
            client_queue_bytes: 64 * 1024 * 1024,
            upstream_queue: 1024,
            upstream_queue_bytes: 64 * 1024 * 1024,
            per_client_in_flight: 64,
            global_in_flight: 1024,
            register_leases: true,
            handle_signals: true,
            http_port: None,
            max_protocol_upstreams: DEFAULT_MAX_PROTOCOL_UPSTREAMS,
        }
    }
}

/// Upstreams one server may have for different protocol versions.
pub const DEFAULT_MAX_PROTOCOL_UPSTREAMS: usize = 3;
