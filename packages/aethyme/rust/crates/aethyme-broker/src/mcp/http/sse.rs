use super::*;

/// The JSON-RPC messages in an SSE body, one per event with data; an event
/// over [`MAX_MESSAGE_BYTES`] is an error.
pub fn sse_messages(body: &mut dyn BufRead, mut each: impl FnMut(Value)) -> io::Result<()> {
    let mut data = String::new();
    loop {
        let mut line = String::new();
        let read = read_line_capped(body, &mut line)?;
        let line_text = line.trim_end_matches(['\r', '\n']);
        if read == 0 || line_text.is_empty() {
            if !data.is_empty() {
                if let Ok(message) = serde_json::from_str::<Value>(&data) {
                    each(message);
                }
                data.clear();
            }
            if read == 0 {
                return Ok(());
            }
            continue;
        }
        if let Some(value) = line_text.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(value.strip_prefix(' ').unwrap_or(value));
            if data.len() > MAX_MESSAGE_BYTES {
                return Err(too_large("an SSE event"));
            }
        }
        // `event:`, `id:`, `retry:` and comments carry nothing the bridge uses.
    }
}
