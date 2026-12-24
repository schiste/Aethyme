//! The MCP stdio client that talks to the bridge.

use super::*;

pub(super) struct McpStdioClient {
    pub(super) child: Child,
    pub(super) stdin: Option<ChildStdin>,
    pub(super) responses: Receiver<Result<String, String>>,
    pub(super) reader: Option<JoinHandle<()>>,
    pub(super) next_request_id: u64,
}

impl McpStdioClient {
    pub(super) fn connect(command: &mut Command) -> Result<Self, String> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("could not launch the Chau7 MCP bridge: {error}"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "Chau7 MCP bridge has no stdout pipe".to_string())?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "Chau7 MCP bridge has no stdin pipe".to_string())?;
        let (sender, responses) = mpsc::channel();
        let reader = match thread::Builder::new()
            .name("aethyme-chau7-mcp-reader".into())
            .spawn(move || read_responses(stdout, sender))
        {
            Ok(reader) => reader,
            Err(error) => {
                crate::warn_unrecorded(
                    "terminate Chau7 MCP bridge after reader startup failed",
                    child.kill(),
                );
                crate::warn_unrecorded(
                    "reap Chau7 MCP bridge after reader startup failed",
                    child.wait(),
                );
                return Err(format!("could not start the Chau7 MCP reader: {error}"));
            }
        };
        let mut client = Self {
            child,
            stdin: Some(stdin),
            responses,
            reader: Some(reader),
            next_request_id: 1,
        };

        client.request(
            "initialize",
            json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {
                    "name": "aethyme-broker",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }),
        )?;
        client.notify("notifications/initialized", json!({}))?;
        Ok(client)
    }

    pub(super) fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_request_id;
        self.next_request_id += 1;
        self.write_message(json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }))?;

        let deadline = Instant::now() + MCP_RESPONSE_TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(format!("timed out waiting for Chau7 MCP {method}"));
            }
            let line = match self.responses.recv_timeout(remaining) {
                Ok(Ok(line)) => line,
                Ok(Err(error)) => return Err(error),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    return Err(format!("timed out waiting for Chau7 MCP {method}"));
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("Chau7 MCP bridge closed before replying".into());
                }
            };
            let message: Value = serde_json::from_str(&line)
                .map_err(|error| format!("Chau7 MCP returned invalid JSON: {error}"))?;
            if message.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if let Some(error) = message.get("error") {
                return Err(format!("Chau7 MCP request failed: {error}"));
            }
            return message
                .get("result")
                .cloned()
                .ok_or_else(|| "Chau7 MCP response has no result".into());
        }
    }

    fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        self.write_message(json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        }))
    }

    fn write_message(&mut self, message: Value) -> Result<(), String> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| "Chau7 MCP bridge input is closed".to_string())?;
        serde_json::to_writer(&mut *stdin, &message)
            .map_err(|error| format!("could not encode Chau7 MCP request: {error}"))?;
        stdin
            .write_all(b"\n")
            .and_then(|()| stdin.flush())
            .map_err(|error| format!("could not send Chau7 MCP request: {error}"))
    }
}
