use super::*;

impl Router {
    /// One message from the upstream, routed.
    pub fn upstream_message(&mut self, mut message: Value) -> Vec<Route> {
        match jsonrpc::kind(&message) {
            Kind::Response => {
                let Some(hub_id) = message.get("id").and_then(Value::as_u64) else {
                    self.dropped.unmatched_responses += 1;
                    return Vec::new();
                };
                let failed = message.get("error").is_some();
                // A re-subscription after a restart: nobody waits for it, but
                // a refusal must reach that URI's subscribers.
                if let Some(uri) = self.resubscribes.remove(&hub_id) {
                    if !failed {
                        return Vec::new();
                    }
                    self.dropped.failed_resubscribes += 1;
                    let changed =
                        json!({"jsonrpc": "2.0", "method": "notifications/resources/list_changed"});
                    let routes: Vec<Route> = self
                        .subscribers(&uri)
                        .into_iter()
                        .map(|client| Route::Client(client, changed.clone()))
                        .collect();
                    self.subscriptions.remove(&uri);
                    return routes;
                }
                // Unknown or late (its client left): dropped.
                let Some(pending) = self.settle(hub_id) else {
                    self.dropped.unmatched_responses += 1;
                    return Vec::new();
                };
                // A failed first subscribe leaves nobody subscribed.
                if failed
                    && let Some(uri) = &pending.subscribes
                    && let Some(subscribers) = self.subscriptions.get_mut(uri)
                {
                    subscribers.remove(&pending.client);
                    if subscribers.is_empty() {
                        self.subscriptions.remove(uri);
                    }
                }
                message["id"] = pending.original_id;
                vec![Route::Client(pending.client, message)]
            }
            Kind::Notification => {
                let method = message
                    .get("method")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                match method.as_str() {
                    "notifications/progress" => {
                        let Some(token) = message
                            .pointer("/params/progressToken")
                            .and_then(Value::as_u64)
                        else {
                            return Vec::new();
                        };
                        let Some((client, original)) = self.progress.get(&token).cloned() else {
                            return Vec::new();
                        };
                        if let Some(slot) = message.pointer_mut("/params/progressToken") {
                            *slot = original;
                        }
                        vec![Route::Client(client, message)]
                    }
                    "notifications/message" => {
                        self.dropped.log_messages += 1;
                        Vec::new()
                    }
                    "notifications/resources/updated" => {
                        let Some(uri) = message.pointer("/params/uri").and_then(Value::as_str)
                        else {
                            return Vec::new();
                        };
                        self.subscribers(uri)
                            .into_iter()
                            .map(|client| Route::Client(client, message.clone()))
                            .collect()
                    }
                    // The hub sends no requests a client could see cancelled.
                    "notifications/cancelled" => Vec::new(),
                    known if BROADCAST_NOTIFICATIONS.contains(&known) => {
                        vec![Route::Broadcast(message)]
                    }
                    // Anything else may be session-scoped: not shared.
                    _ => {
                        self.dropped.notifications += 1;
                        Vec::new()
                    }
                }
            }
            Kind::Request => {
                let original = message.get("id").cloned().unwrap_or(Value::Null);
                if message.get("method").and_then(Value::as_str) == Some("ping") {
                    return vec![Route::Upstream(success(original))];
                }
                self.dropped.server_requests += 1;
                vec![Route::Upstream(jsonrpc::error_response(
                    original,
                    METHOD_NOT_FOUND,
                    "a shared aethyme mcp hub declares no client capabilities",
                    None,
                ))]
            }
            Kind::Invalid => Vec::new(),
        }
    }
}
