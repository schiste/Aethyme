//! Answering one HTTP request of the fake server.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use super::{FakeOptions, Sessions};

fn respond(
    stream: &mut TcpStream,
    status: &str,
    headers: &[(&str, String)],
    body: &[u8],
) -> std::io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

pub(super) fn handle(
    mut stream: TcpStream,
    sessions: &Sessions,
    options: &FakeOptions,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    reader.read_line(&mut request_line)?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let mut length = 0usize;
    let mut session: Option<String> = None;
    let mut authorization: Option<String> = None;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            let value = value.trim().to_string();
            match name.to_ascii_lowercase().as_str() {
                "content-length" => length = value.parse().unwrap_or(0),
                "mcp-session-id" => session = Some(value),
                "authorization" => authorization = Some(value),
                _ => {}
            }
        }
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body)?;
    if let Some(token) = &options.token
        && authorization.as_deref() != Some(format!("Bearer {token}").as_str())
    {
        return respond(&mut stream, &options.unauthenticated_status, &[], b"");
    }
    let known = |id: &Option<String>| {
        id.as_ref()
            .is_some_and(|id| sessions.known.lock().unwrap().contains(id))
    };
    match method.as_str() {
        "GET" => return respond(&mut stream, "405 Method Not Allowed", &[], b""),
        "DELETE" => {
            if let Some(id) = &session {
                sessions.known.lock().unwrap().remove(id);
            }
            return respond(&mut stream, "200 OK", &[], b"");
        }
        "POST" => {}
        _ => return respond(&mut stream, "400 Bad Request", &[], b""),
    }
    let message: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let id = message.get("id").cloned();
    let rpc_method = message
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if rpc_method == "initialize" {
        let new_session = format!("s{}", sessions.next.fetch_add(1, Ordering::Relaxed));
        sessions.known.lock().unwrap().insert(new_session.clone());
        let reply = json!({"jsonrpc": "2.0", "id": id, "result": {
            "protocolVersion": "2025-06-18",
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "fake-http", "version": "1"},
        }});
        return respond(
            &mut stream,
            "200 OK",
            &[
                ("Content-Type", "application/json".into()),
                ("Mcp-Session-Id", new_session),
            ],
            reply.to_string().as_bytes(),
        );
    }
    if !known(&session) {
        return respond(&mut stream, "404 Not Found", &[], b"");
    }
    let Some(id) = id else {
        return respond(&mut stream, "202 Accepted", &[], b"");
    };
    if message.get("method").is_none() {
        return respond(&mut stream, "202 Accepted", &[], b"");
    }
    let tool = message
        .pointer("/params/name")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let reply = json!({"jsonrpc": "2.0", "id": id, "result": {
        "session": session,
        "text": std::process::id().to_string(),
    }});
    match tool {
        "hang" => thread::sleep(Duration::from_secs(30)),
        "forget" => sessions.known.lock().unwrap().clear(),
        _ => {}
    }
    if tool == "plain" || tool == "forget" {
        return respond(
            &mut stream,
            "200 OK",
            &[("Content-Type", "application/json".into())],
            reply.to_string().as_bytes(),
        );
    }
    // SSE over chunked encoding: a progress notification, then the reply.
    let event = |value: &Value| format!("event: message\ndata: {value}\n\n");
    let mut events = event(
        &json!({"jsonrpc": "2.0", "method": "notifications/progress",
        "params": {"progressToken": "t", "progress": 1}}),
    );
    events.push_str(&event(&reply));
    let head = "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n";
    stream.write_all(head.as_bytes())?;
    for chunk in events.as_bytes().chunks(17) {
        stream.write_all(format!("{:x}\r\n", chunk.len()).as_bytes())?;
        stream.write_all(chunk)?;
        stream.write_all(b"\r\n")?;
    }
    stream.write_all(b"0\r\n\r\n")?;
    stream.flush()
}
