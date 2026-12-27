use super::*;

/// Counters per key, kept in memory and reported by `status`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct KeyCounters {
    pub name: String,
    pub clients_connected: u64,
    pub clients_disconnected: u64,
    pub requests: u64,
    pub errors: u64,
    pub cancellations: u64,
    pub crashes: u64,
    pub restarts: u64,
    pub queue_overflows: u64,
    pub refused_server_requests: u64,
    pub dropped_log_messages: u64,
    pub dropped_notifications: u64,
    pub failed_resubscribes: u64,
    /// Non-JSON lines an upstream wrote on stdout (ignored).
    pub mcp_upstream_non_json_line: u64,
    /// Upstream responses to an id the hub never forwarded (dropped).
    pub mcp_upstream_unmatched_response: u64,
    pub fallbacks: BTreeMap<String, u64>,
    /// Start attempts repeated after a transient failure (a spawn error, a
    /// lease that could not be registered).
    pub start_retries: u64,
    /// Clients served by a per-protocol-version upstream instead of being
    /// refused for asking another version than the first client.
    pub protocol_splits: u64,
    pub memory_kib: Option<u64>,
    /// HTTP upstreams: how long the last start took to listen.
    pub last_listen_ms: Option<u64>,
    /// HTTP clients disconnected because their upstream exited.
    pub http_sessions_ended: u64,
    #[serde(skip)]
    pub(super) memory_sampled: Option<Instant>,
}

#[derive(Debug, Clone)]
pub(super) struct Spec {
    pub(super) name: String,
    pub(super) argv: Vec<String>,
    pub(super) cwd: PathBuf,
    pub(super) env: Vec<(String, String)>,
    pub(super) digest: String,
    /// `transport = "http"`: the path the server answers on. The hub only
    /// runs such a server; each client talks HTTP to it directly.
    pub(super) http_path: Option<String>,
    /// How an HTTP upstream authenticates its clients.
    pub(super) http_auth: Option<HttpAuth>,
}

pub(super) enum Init {
    NotStarted,
    Pending,
    Ready(Value),
    Failed(String),
}

pub(super) struct Lease {
    pub(super) lease_id: String,
    pub(super) generation: u64,
    pub(super) token: String,
}

pub(super) struct UpstreamState {
    pub(super) writer: Option<Outbox>,
    pub(super) pid: Option<u32>,
    pub(super) router: Router,
    pub(super) clients: HashMap<ClientId, ClientHandle>,
    pub(super) init: Init,
    pub(super) protocol: Option<String>,
    /// The version the upstream answered with, for re-initializing when the
    /// first client sent none.
    pub(super) negotiated: Option<String>,
    pub(super) initialized_once: bool,
    pub(super) announce_on_ready: bool,
    pub(super) held: Vec<(ClientId, Value)>,
    pub(super) idle_since: Option<Instant>,
    pub(super) generation: u64,
    pub(super) phase: ProcessPhase,
    pub(super) backoff: Duration,
    pub(super) lease: Option<Lease>,
    pub(super) record: Option<PathBuf>,
    /// The last generation whose process was reaped: its pid (and process
    /// group id) may since belong to someone else.
    pub(super) reaped: u64,
    /// An HTTP upstream's port, kept across restarts so clients' URLs stay
    /// valid, and its registry lease.
    pub(super) port: Option<u16>,
    pub(super) port_lease: Option<Lease>,
    /// The bearer token of the running HTTP upstream (new for every start).
    pub(super) token: Option<String>,
    /// When a non-JSON stdout line was last logged (rate limit).
    pub(super) last_noise_log: Option<Instant>,
}

pub(super) struct Upstream {
    pub(super) key: String,
    /// The server's own key: equal to `key` except for a per-protocol-version
    /// upstream, which shares its family with the first one.
    pub(super) family: String,
    pub(super) key_short: String,
    pub(super) spec: Spec,
    pub(super) state: Mutex<UpstreamState>,
    pub(super) ready: Condvar,
}

pub(super) struct HubState {
    pub(super) upstreams: HashMap<String, Arc<Upstream>>,
    pub(super) unhealthy: HashMap<String, (Instant, String)>,
    pub(super) crashes: HashMap<String, VecDeque<Instant>>,
    pub(super) counters: BTreeMap<String, KeyCounters>,
    pub(super) attaching: usize,
    pub(super) ever_attached: bool,
    pub(super) last_activity: Instant,
    pub(super) stopping: bool,
    /// Why this hub last could not verify an HTTP upstream's listener or
    /// token (for example a sandbox hiding the socket table); `None` once
    /// one verified.
    pub(super) http_unverifiable: Option<String>,
    /// Attaches refused before any upstream was known, by reason (peer,
    /// trust and request refusals); shown in `status` as `refusals`.
    pub(super) refusals: BTreeMap<String, u64>,
}

pub(super) struct Hub {
    pub(super) config: HubConfig,
    pub(super) state: Mutex<HubState>,
    pub(super) wake: Condvar,
    pub(super) next_client: AtomicU64,
    pub(super) connections: AtomicUsize,
    pub(super) spawner: Spawner,
    /// This hub's start time, recorded as the owner of its upstreams.
    pub(super) started: String,
}
