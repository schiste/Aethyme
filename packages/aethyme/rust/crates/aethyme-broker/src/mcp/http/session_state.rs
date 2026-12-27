use super::*;

impl Shared {
    pub(super) fn headers(&self, accept: &str) -> Vec<(&'static str, String)> {
        let mut headers = vec![("Accept", accept.to_string())];
        if let Some(token) = &self.token {
            headers.push(("Authorization", format!("Bearer {token}")));
        }
        let session = lock(&self.session);
        if let Some(id) = &session.id {
            headers.push(("Mcp-Session-Id", id.clone()));
        }
        if let Some(protocol) = &session.protocol {
            headers.push(("MCP-Protocol-Version", protocol.clone()));
        }
        headers
    }

    pub(super) fn lose(&self, reason: &str) {
        lock(&self.lost).get_or_insert_with(|| reason.to_string());
    }

    pub(super) fn lost(&self) -> Option<String> {
        lock(&self.lost).clone()
    }

    /// Answer every request still waiting, then write nothing more.
    pub(super) fn finish(&self, text: &str) {
        let waiting: Vec<Value> = lock(&self.pending).drain().map(|(_, id)| id).collect();
        for id in waiting {
            self.emit(&jsonrpc::retryable_error(id, text));
        }
        self.ended.store(true, Ordering::Release);
    }
}
