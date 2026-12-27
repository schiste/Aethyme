use super::*;

impl FrontDoor {
    /// Bind the listener. Anything but a loopback address is refused.
    pub fn bind(
        config: FrontDoorConfig,
        resolver: Arc<dyn TrustedServerResolver>,
    ) -> io::Result<Self> {
        if !config.address.is_loopback() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "the MCP front door binds loopback addresses only, not {}",
                    config.address
                ),
            ));
        }
        let listener = TcpListener::bind(SocketAddr::new(config.address, config.port))?;
        let port = listener.local_addr()?.port();
        let shared = Arc::new(Shared {
            config,
            port,
            resolver,
            launches: Mutex::new(HashMap::new()),
            sessions: Mutex::new(HashMap::new()),
            counters: Counters::default(),
            stop: AtomicBool::new(false),
            stop_signal: Mutex::new(None),
            connections: AtomicUsize::new(0),
            started: Instant::now(),
            last_request: Mutex::new(Instant::now()),
            throttle: Mutex::new(HashMap::new()),
        });
        Ok(Self { listener, shared })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    pub fn stop_handle(&self) -> io::Result<StopHandle> {
        Ok(StopHandle {
            shared: Arc::clone(&self.shared),
            address: self.listener.local_addr()?,
        })
    }
}
