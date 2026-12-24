use super::*;

/// Where the bridge writes: the agent's stdout, one message per line.
pub type Output = Arc<Mutex<Box<dyn Write + Send>>>;

/// The agent's stdout as a bridge output.
pub fn stdout_output() -> Output {
    Arc::new(Mutex::new(Box::new(io::stdout())))
}

/// How a bridge runs.
pub struct BridgeOptions {
    /// Sent as `Authorization: Bearer`.
    pub token: Option<String>,
    /// See [`IDLE_TIMEOUT`].
    pub idle_timeout: Duration,
    /// Set by the caller when the server is gone (the hub closed).
    pub stop: Arc<AtomicBool>,
}

impl BridgeOptions {
    pub fn new(token: Option<String>) -> Self {
        Self {
            token,
            idle_timeout: IDLE_TIMEOUT,
            stop: Arc::new(AtomicBool::new(false)),
        }
    }
}

/// How a bridge ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    /// The agent closed its input.
    Done,
    /// The server ended the session or went away; why.
    SessionLost(String),
    /// The URL is not a loopback HTTP URL.
    InvalidUrl,
}

impl Ended {
    pub fn code(&self) -> u8 {
        match self {
            Self::Done => crate::exit_status::SUCCESS,
            Self::SessionLost(_) | Self::InvalidUrl => crate::exit_status::FAILED,
        }
    }
}
