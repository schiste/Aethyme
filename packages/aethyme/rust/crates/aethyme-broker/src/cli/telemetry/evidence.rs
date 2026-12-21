//! Optional correlation for a single process tree. Never accept request text or a file name.
use serde_json::{Value, json};

fn valid(value: &str) -> bool {
    let b = value.as_bytes();
    b.len() == 36
        && b[14] == b'4'
        && matches!(b[19].to_ascii_lowercase(), b'8' | b'9' | b'a' | b'b')
        && b.iter().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                *c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

pub(super) fn attach(fields: &mut serde_json::Map<String, Value>) {
    if let Ok(value) = std::env::var("AETHYME_KNOWLEDGE_TRACE")
        && valid(&value)
    {
        fields.insert("knowledge_trace".into(), json!(value.to_ascii_lowercase()));
    }
}

#[test]
fn accept_random_host_handles_only() {
    assert!(valid("9bc5a419-6c8c-4980-8d5f-9f382167c6d6"));
    for s in [
        "",
        "private/prompt",
        "9bc5a419-6c8c-1980-8d5f-9f382167c6d6",
        "9bc5a419-6c8c-4980-zd5f-9f382167c6d6",
        "9bc5a419-6c8c-4980-8d5f-9f382167c6d6\n",
    ] {
        assert!(!valid(s));
    }
}
