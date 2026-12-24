use super::*;

impl TrustedAttach {
    /// This host's configuration, read with the hub's own environment.
    pub fn production() -> Self {
        Self {
            resolver: Arc::new(HostResolver::from_environment()),
        }
    }
}
