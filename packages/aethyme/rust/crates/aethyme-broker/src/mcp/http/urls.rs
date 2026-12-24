use super::*;

/// `argv` with every `{port}` replaced.
pub fn with_port(argv: &[String], port: u16) -> Vec<String> {
    argv.iter()
        .map(|element| element.replace("{port}", &port.to_string()))
        .collect()
}

/// The loopback URL of a server on `port`.
pub fn url(port: u16, path: &str) -> String {
    format!("http://127.0.0.1:{port}{path}")
}

/// Where a loopback URL points.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub address: SocketAddr,
    pub path: String,
}

/// Parse `http://127.0.0.1:<port><path>`; anything else is refused.
pub fn parse_url(url: &str) -> Option<Target> {
    let rest = url.strip_prefix("http://127.0.0.1:")?;
    let (port, path) = match rest.find('/') {
        Some(slash) => (&rest[..slash], &rest[slash..]),
        None => (rest, "/"),
    };
    Some(Target {
        address: SocketAddr::from((Ipv4Addr::LOCALHOST, port.parse::<u16>().ok()?)),
        path: path.to_string(),
    })
}
