//! Reading responses, and serving the client as the Chau7 API.

use super::*;

impl Chau7Api for McpStdioClient {
    fn tabs(&mut self) -> Result<Vec<Chau7Tab>, String> {
        let response =
            self.request("tools/call", json!({ "name": "tab_list", "arguments": {} }))?;
        let payload = unwrap_tool_payload(response)?;
        let payload = if let Value::String(encoded) = payload {
            serde_json::from_str(&encoded)
                .map_err(|error| format!("Chau7 tab list is invalid JSON: {error}"))?
        } else {
            payload
        };
        let tabs = match &payload {
            Value::Array(_) => payload.clone(),
            Value::Object(object) => object
                .get("tabs")
                .or_else(|| object.get("items"))
                .cloned()
                .ok_or_else(|| "Chau7 tab list has no tabs array".to_string())?,
            _ => return Err("Chau7 tab list is not an array".into()),
        };
        serde_json::from_value(tabs)
            .map_err(|error| format!("Chau7 tab list has an unknown shape: {error}"))
    }

    fn rename_tab(&mut self, tab_id: &str, title: &str) -> Result<(), String> {
        let response = self.request(
            "tools/call",
            json!({
                "name": "tab_rename",
                "arguments": { "tab_id": tab_id, "title": title },
            }),
        )?;
        unwrap_tool_payload(response).map(|_| ())
    }
}

fn unwrap_tool_payload(response: Value) -> Result<Value, String> {
    if response.get("isError").and_then(Value::as_bool) == Some(true) {
        let detail = response
            .get("content")
            .and_then(Value::as_array)
            .and_then(|items| {
                items.iter().find_map(|item| {
                    (item.get("type").and_then(Value::as_str) == Some("text"))
                        .then(|| item.get("text").and_then(Value::as_str))
                        .flatten()
                })
            })
            .unwrap_or("Chau7 API rejected the request");
        return Err(detail.to_string());
    }
    if let Some(structured) = response.get("structuredContent") {
        return Ok(structured.clone());
    }
    if let Some(text) = response
        .get("content")
        .and_then(Value::as_array)
        .and_then(|items| {
            items.iter().find_map(|item| {
                (item.get("type").and_then(Value::as_str) == Some("text"))
                    .then(|| item.get("text").and_then(Value::as_str))
                    .flatten()
            })
        })
    {
        return Ok(Value::String(text.to_string()));
    }
    Ok(response)
}

pub(super) fn read_responses(
    stdout: impl std::io::Read,
    sender: mpsc::Sender<Result<String, String>>,
) {
    for line in BufReader::new(stdout).lines() {
        match line {
            Ok(line) => {
                if sender.send(Ok(line)).is_err() {
                    break;
                }
            }
            Err(error) => {
                if sender
                    .send(Err(format!("could not read Chau7 MCP response: {error}")))
                    .is_err()
                {
                    return;
                }
                break;
            }
        }
    }
}
