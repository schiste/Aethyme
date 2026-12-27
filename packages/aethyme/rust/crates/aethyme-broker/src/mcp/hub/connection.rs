use super::*;

pub(super) fn hello_reply(ok: bool, reason: Option<&str>) -> Vec<u8> {
    let mut reply = json!({"hub": 1, "ok": ok});
    if let Some(reason) = reason {
        reply["reason"] = json!(reason);
    }
    jsonrpc::encode(&reply)
}

impl Drop for ConnectionSlot<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// The hello line within `deadline` overall: every read gets only the time
/// that is left, so a client dripping bytes cannot hold a connection (or
/// anything waiting behind it) open.
pub(super) fn read_hello(
    stream: &UnixStream,
    reader: &mut BufReader<UnixStream>,
    deadline: Instant,
) -> io::Result<Option<Vec<u8>>> {
    use std::io::BufRead;
    let mut line = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::Error::from(io::ErrorKind::TimedOut));
        }
        stream.set_read_timeout(Some(left))?;
        let available = match reader.fill_buf() {
            Ok(available) => available,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if available.is_empty() {
            return Ok((!line.is_empty()).then_some(line));
        }
        if let Some(position) = available.iter().position(|byte| *byte == b'\n') {
            line.extend_from_slice(&available[..position]);
            reader.consume(position + 1);
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            return Ok(Some(line));
        }
        let length = available.len();
        line.extend_from_slice(available);
        reader.consume(length);
        if line.len() > MAX_HELLO_BYTES {
            return Err(io::Error::from(io::ErrorKind::InvalidData));
        }
    }
}

pub(super) fn handle_connection(hub: &Arc<Hub>, mut stream: UnixStream) {
    let open = hub.connections.fetch_add(1, Ordering::AcqRel) + 1;
    let _slot = ConnectionSlot(&hub.connections);
    let deadline = Instant::now() + HELLO_TIMEOUT;
    // The peer is judged first, while it is certainly the process that
    // connected, and before it can delay anything by being slow to speak.
    let peer: Result<(), &'static str> = match &hub.config.peers {
        Some(peers) => peers.inspect(&stream, transport::owner()),
        None => Ok(()),
    };
    let Ok(read_half) = stream.try_clone() else {
        crate::warn_unrecorded(
            "refuse an MCP hub connection without a free descriptor",
            stream.write_all(&hello_reply(
                false,
                Some(super::super::open_files::EXHAUSTED),
            )),
        );
        return;
    };
    let mut reader = BufReader::new(read_half);
    let Ok(Some(line)) = read_hello(&stream, &mut reader, deadline) else {
        return;
    };
    // The deadline covered the hello; later reads wait as long as a client
    // takes between messages.
    if stream.set_read_timeout(None).is_err() {
        return;
    }
    let Ok(hello) = serde_json::from_slice::<Value>(&line) else {
        return;
    };
    if hello.get("hub").and_then(Value::as_u64) != Some(1) {
        return;
    }
    if open > hub.config.max_connections {
        crate::warn_unrecorded(
            "refuse an MCP hub connection",
            stream.write_all(&hello_reply(false, Some("too_many_connections"))),
        );
        return;
    }
    match hello.get("op").and_then(Value::as_str) {
        Some("status") => {
            // The counters name servers and refusals: only a peer that may
            // attach may read them.
            if let Err(reason) = peer {
                hub.refuse_attach(&mut stream, "status", reason);
                return;
            }
            crate::warn_unrecorded(
                "answer an MCP hub status request",
                stream.write_all(&jsonrpc::encode(&status(hub))),
            );
        }
        Some("attach") => attach(hub, stream, reader, &hello, peer),
        Some("attach_by_name") => attach_by_name(hub, stream, reader, &hello, peer),
        _ => {}
    }
}
