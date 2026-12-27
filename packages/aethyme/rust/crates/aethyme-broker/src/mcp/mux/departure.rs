use super::*;

impl Router {
    pub(super) fn settle(&mut self, hub_id: u64) -> Option<Pending> {
        let pending = self.pending.remove(&hub_id)?;
        self.by_client
            .remove(&(pending.client, id_key(&pending.original_id)));
        if let Some(count) = self.per_client.get_mut(&pending.client) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.per_client.remove(&pending.client);
            }
        }
        if let Some(token) = pending.progress {
            self.progress.remove(&token);
        }
        Some(pending)
    }

    /// A client went away: its requests are cancelled upstream, its tokens
    /// and log level forgotten, and its subscriptions released (the upstream
    /// is unsubscribed from URIs nobody else follows).
    pub fn client_gone(&mut self, client: ClientId) -> Vec<Value> {
        let mut upstream = Vec::new();
        let mut ids: Vec<u64> = self
            .pending
            .iter()
            .filter(|(_, pending)| pending.client == client)
            .map(|(id, _)| *id)
            .collect();
        ids.sort_unstable();
        for id in ids {
            if self.settle(id).is_some() {
                upstream.push(json!({
                    "jsonrpc": "2.0",
                    "method": "notifications/cancelled",
                    "params": {"requestId": id, "reason": "client disconnected"},
                }));
            }
        }
        self.progress.retain(|_, (owner, _)| *owner != client);
        self.log_levels.remove(&client);
        let mut released = Vec::new();
        self.subscriptions.retain(|uri, subscribers| {
            if subscribers.remove(&client) && subscribers.is_empty() {
                released.push(uri.clone());
                return false;
            }
            true
        });
        for uri in released {
            // Nobody waits for this answer: its id is not pending.
            let id = self.allocate();
            upstream.push(json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "resources/unsubscribe",
                "params": {"uri": uri},
            }));
        }
        upstream
    }
}
