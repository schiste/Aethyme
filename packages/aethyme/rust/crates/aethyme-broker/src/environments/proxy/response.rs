//! Writing proxy responses.

use super::content_type;
use crate::environments::routes::Route;
use serde_json::json;
use std::io::{self, Write};
use std::net::TcpStream;

pub(super) fn respond(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    extra: &[(&str, String)],
    body: &[u8],
) -> io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (name, value) in extra {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

pub(super) fn respond_json(
    stream: &mut TcpStream,
    status: &str,
    value: serde_json::Value,
    extra: &[(&str, String)],
) -> io::Result<()> {
    respond(
        stream,
        status,
        "application/json",
        extra,
        value.to_string().as_bytes(),
    )
}

pub(super) fn route_snapshot_unavailable(client: &mut TcpStream, reason: &str) -> io::Result<()> {
    respond_json(
        client,
        "503 Service Unavailable",
        json!({
            "error": reason,
            "next_action": "inspect `aethyme env routes` and retry after the shared redeploy settles"
        }),
        &[("Retry-After", "1".into())],
    )
}

pub(super) fn path_target_unavailable(
    client: &mut TcpStream,
    route: &Route,
    reason: &str,
) -> io::Result<()> {
    respond_json(
        client,
        "503 Service Unavailable",
        json!({
            "env_id": route.env_id,
            "component": route.component,
            "error": reason,
            "next_action": "aethyme env routes",
        }),
        &[("Retry-After", "5".into())],
    )
}
