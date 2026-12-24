use super::*;

impl Router {
    /// The log level a client asked for, if any.
    pub fn log_level(&self, client: ClientId) -> Option<&Value> {
        self.log_levels.get(&client)
    }

    /// Clients subscribed to `uri`.
    pub fn subscribers(&self, uri: &str) -> Vec<ClientId> {
        self.subscriptions
            .get(uri)
            .map(|clients| clients.iter().copied().collect())
            .unwrap_or_default()
    }

    /// After a restart, subscribe the new process to every URI clients still
    /// follow. A refusal later sends those clients
    /// `notifications/resources/list_changed` so they re-read.
    pub fn resubscribe(&mut self) -> Vec<Value> {
        let uris: Vec<String> = self.subscriptions.keys().cloned().collect();
        uris.into_iter()
            .map(|uri| {
                let id = self.allocate();
                self.resubscribes.insert(id, uri.clone());
                json!({"jsonrpc": "2.0", "id": id, "method": "resources/subscribe",
                       "params": {"uri": uri}})
            })
            .collect()
    }

    /// The upstream died: every in-flight request fails with a retryable
    /// error. Subscriptions are kept, to be renewed by [`Router::resubscribe`]
    /// once a new process is initialized.
    pub fn fail_all(&mut self, reason: &str) -> Vec<(ClientId, Value)> {
        let pending = std::mem::take(&mut self.pending);
        self.by_client.clear();
        self.per_client.clear();
        self.progress.clear();
        self.resubscribes.clear();
        // A first subscribe still in flight never took effect.
        for pending in pending.values() {
            if let Some(uri) = &pending.subscribes
                && let Some(subscribers) = self.subscriptions.get_mut(uri)
            {
                subscribers.remove(&pending.client);
                if subscribers.is_empty() {
                    self.subscriptions.remove(uri);
                }
            }
        }
        let mut failed: Vec<(u64, ClientId, Value)> = pending
            .into_iter()
            .map(|(id, pending)| {
                (
                    id,
                    pending.client,
                    jsonrpc::retryable_error(pending.original_id, reason),
                )
            })
            .collect();
        failed.sort_by_key(|(id, _, _)| *id);
        failed
            .into_iter()
            .map(|(_, client, error)| (client, error))
            .collect()
    }
}
