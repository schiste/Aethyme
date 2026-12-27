use super::*;

/// A free loopback port, for a private server (the OS picks it).
pub fn free_port() -> io::Result<u16> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    Ok(listener.local_addr()?.port())
}

/// Whether `port` can be bound on loopback right now (bound and released).
pub fn port_free(port: u16) -> bool {
    TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok()
}

/// A fresh random bearer token (hex).
pub fn new_token() -> io::Result<String> {
    Ok(super::super::secret::random_bytes()?
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}
