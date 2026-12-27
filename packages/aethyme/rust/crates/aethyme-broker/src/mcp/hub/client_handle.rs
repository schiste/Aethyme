use super::*;

/// What the hub delivers to a client: JSON-RPC lines for a stdio client;
/// nothing for an HTTP client, which talks to its server directly.
pub(super) enum ClientKind {
    Stdio(Outbox),
    Http,
}

pub(super) struct ClientHandle {
    pub(super) kind: ClientKind,
    pub(super) stream: UnixStream,
}

impl ClientHandle {
    /// Queue `bytes` for a stdio client; false when its queue is full. An
    /// HTTP client is never sent anything, so there is nothing to refuse.
    pub(super) fn offer(&self, bytes: Vec<u8>) -> bool {
        match &self.kind {
            ClientKind::Stdio(outbox) => outbox.offer(bytes),
            ClientKind::Http => true,
        }
    }

    pub(super) fn is_http(&self) -> bool {
        matches!(self.kind, ClientKind::Http)
    }
}
