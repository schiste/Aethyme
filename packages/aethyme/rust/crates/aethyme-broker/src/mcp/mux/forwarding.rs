use super::*;

/// Ids compare by their JSON text, so `1` and `"1"` stay distinct.
pub(super) fn id_key(id: &Value) -> String {
    id.to_string()
}

pub(super) fn success(id: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": {}})
}

impl Router {
    /// Track a request bound for the upstream and rewrite its id and token.
    pub(super) fn forward(&mut self, client: ClientId, message: Value) -> Value {
        self.forward_tracking(client, message, None)
    }

    pub(super) fn forward_tracking(
        &mut self,
        client: ClientId,
        mut message: Value,
        subscribes: Option<String>,
    ) -> Value {
        let original = message.get("id").cloned().unwrap_or(Value::Null);
        let hub_id = self.allocate();
        let mut progress = None;
        if let Some(token) = message.pointer("/params/_meta/progressToken").cloned() {
            let hub_token = self.allocate();
            self.progress.insert(hub_token, (client, token));
            if let Some(slot) = message.pointer_mut("/params/_meta/progressToken") {
                *slot = json!(hub_token);
            }
            progress = Some(hub_token);
        }
        self.by_client.insert((client, id_key(&original)), hub_id);
        *self.per_client.entry(client).or_default() += 1;
        self.pending.insert(
            hub_id,
            Pending {
                client,
                original_id: original,
                progress,
                subscribes,
            },
        );
        message["id"] = json!(hub_id);
        message
    }
}
