use super::*;

impl Router {
    /// A client request: forwarded (rewritten) or answered by the hub.
    pub fn client_request(&mut self, client: ClientId, message: Value) -> Action {
        let id = message.get("id").cloned().unwrap_or(Value::Null);
        if self.by_client.contains_key(&(client, id_key(&id))) {
            return Action::Reply(jsonrpc::error_response(
                id,
                INVALID_REQUEST,
                "this id is already used by a request still in flight",
                None,
            ));
        }
        let uri = message
            .pointer("/params/uri")
            .and_then(Value::as_str)
            .map(str::to_string);
        match message.get("method").and_then(Value::as_str) {
            Some("logging/setLevel") => {
                let level = message
                    .pointer("/params/level")
                    .cloned()
                    .unwrap_or(Value::Null);
                self.log_levels.insert(client, level);
                Action::Reply(success(id))
            }
            Some("resources/subscribe") => {
                let Some(uri) = uri else {
                    return Action::Upstream(self.forward(client, message));
                };
                let subscribers = self.subscriptions.entry(uri.clone()).or_default();
                let first = subscribers.is_empty();
                subscribers.insert(client);
                if first {
                    Action::Upstream(self.forward_tracking(client, message, Some(uri)))
                } else {
                    Action::Reply(success(id))
                }
            }
            Some("resources/unsubscribe") => {
                let Some(uri) = uri else {
                    return Action::Upstream(self.forward(client, message));
                };
                let Some(subscribers) = self.subscriptions.get_mut(&uri) else {
                    return Action::Reply(success(id));
                };
                if !subscribers.remove(&client) {
                    return Action::Reply(success(id));
                }
                if subscribers.is_empty() {
                    self.subscriptions.remove(&uri);
                    Action::Upstream(self.forward(client, message))
                } else {
                    Action::Reply(success(id))
                }
            }
            _ => Action::Upstream(self.forward(client, message)),
        }
    }

    /// A client notification for the upstream, if it should reach it.
    pub fn client_notification(&mut self, client: ClientId, mut message: Value) -> Option<Value> {
        match message.get("method").and_then(Value::as_str) {
            Some("notifications/initialized" | "notifications/roots/list_changed") => None,
            Some("notifications/cancelled") => {
                let request = message.pointer("/params/requestId")?.clone();
                let hub_id = *self.by_client.get(&(client, id_key(&request)))?;
                if let Some(slot) = message.pointer_mut("/params/requestId") {
                    *slot = json!(hub_id);
                }
                Some(message)
            }
            _ => Some(message),
        }
    }
}
