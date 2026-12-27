use super::*;

// ---------------------------------------------------------------------------
// State shared by the connection threads

#[derive(Default)]
pub(super) struct Counters {
    pub(super) requests: AtomicU64,
    pub(super) auth_refused: AtomicU64,
    pub(super) refused: AtomicU64,
    pub(super) sessions_opened: AtomicU64,
    pub(super) sessions_closed: AtomicU64,
    pub(super) proxied: AtomicU64,
    pub(super) upstream_errors: AtomicU64,
    /// Non-JSON lines an upstream wrote on stdout (ignored).
    pub(super) mcp_upstream_non_json_line: AtomicU64,
    /// Upstream responses nobody waits for (dropped).
    pub(super) mcp_upstream_unmatched_response: AtomicU64,
}

pub(super) struct Launched {
    pub(super) resolved_at: Instant,
    pub(super) launch: Result<Option<ServerLaunch>, String>,
    pub(super) last_used: Instant,
    pub(super) in_flight: usize,
}

pub(super) struct StdioSession {
    pub(super) server: String,
    pub(super) writer: Mutex<Box<dyn Write + Send>>,
    pub(super) waiters: Mutex<HashMap<String, Sender<Vec<u8>>>>,
    pub(super) last_used: Mutex<Instant>,
    pub(super) closed: AtomicBool,
}

impl StdioSession {
    pub(super) fn close(&self) {
        self.closed.store(true, Ordering::Release);
        // Dropping the senders wakes every request still waiting.
        lock(&self.waiters).clear();
        // Dropping the writer ends what it owns: a per-session process is
        // stopped with it, a hub attachment is let go.
        *lock(&self.writer) = Box::new(io::sink());
    }
}

pub(super) struct Shared {
    pub(super) config: FrontDoorConfig,
    pub(super) port: u16,
    pub(super) resolver: Arc<dyn TrustedServerResolver>,
    pub(super) launches: Mutex<HashMap<String, Launched>>,
    pub(super) sessions: Mutex<HashMap<String, Arc<StdioSession>>>,
    pub(super) counters: Counters,
    pub(super) stop: AtomicBool,
    pub(super) stop_signal: Mutex<Option<Sender<()>>>,
    pub(super) connections: AtomicUsize,
    pub(super) started: Instant,
    pub(super) last_request: Mutex<Instant>,
    pub(super) throttle: Mutex<HashMap<String, Instant>>,
}

/// Stops a running door from another thread.
#[derive(Clone)]
pub struct StopHandle {
    pub(super) shared: Arc<Shared>,
    pub(super) address: SocketAddr,
}

/// A bound front door.
pub struct FrontDoor {
    pub(super) listener: TcpListener,
    pub(super) shared: Arc<Shared>,
}
