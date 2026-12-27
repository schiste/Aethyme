//! Rewriting and forwarding requests.

use super::{Head, splice};
use std::io::{self, Write};
use std::net::TcpStream;
use std::time::Duration;

/// The request head with its `Host` header replaced by `host`.
fn with_host(raw: &[u8], host: &str) -> Vec<u8> {
    let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
        return raw.to_vec();
    };
    let head = String::from_utf8_lossy(&raw[..end]);
    let mut out = String::new();
    for (index, line) in head.split("\r\n").enumerate() {
        let is_host = index > 0
            && line
                .split_once(':')
                .is_some_and(|(name, _)| name.trim().eq_ignore_ascii_case("host"));
        if is_host {
            out.push_str(&format!("Host: {host}"));
        } else {
            out.push_str(line);
        }
        out.push_str("\r\n");
    }
    let mut bytes = out.into_bytes();
    bytes.extend_from_slice(&raw[end + 2..]);
    bytes
}

/// Forward the request to an external `http://host[:port]` (#1296).
pub(super) fn forward_url(client: TcpStream, head: &Head, url: &str) -> io::Result<()> {
    let authority = url
        .strip_prefix("http://")
        .unwrap_or(url)
        .trim_end_matches('/');
    let address = if authority.contains(':') {
        authority.to_string()
    } else {
        format!("{authority}:80")
    };
    let addr = std::net::ToSocketAddrs::to_socket_addrs(&address)?
        .next()
        .ok_or_else(|| io::Error::other(format!("{address} does not resolve")))?;
    let mut upstream = TcpStream::connect_timeout(&addr, Duration::from_secs(5))?;
    client.set_read_timeout(None)?;
    upstream.write_all(&with_host(&head.raw, authority))?;
    splice(client, upstream)
}
