//! Pretty JSON with a stable key order.

// ── Order-preserving JSON helpers ─────────────────────────────────────

/// Re-indent compact JSON with 2-space indentation, preserving key
/// order — the textual equivalent of Python's
/// `json.dumps(json.loads(s), indent=2)` for JSON that contains no
/// insignificant whitespace (the engine emits compact JSON).
pub fn pretty_json(compact: &str) -> String {
    let mut out = String::with_capacity(compact.len() * 2);
    let mut depth: usize = 0;
    let mut in_string = false;
    let mut escaped = false;
    let mut chars = compact.chars().peekable();
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match c {
            '"' => {
                in_string = true;
                out.push(c);
            }
            '{' | '[' => {
                let close = if c == '{' { '}' } else { ']' };
                // Empty containers stay inline, matching json.dumps.
                if chars.peek() == Some(&close) {
                    out.push(c);
                    out.push(close);
                    chars.next();
                    continue;
                }
                depth += 1;
                out.push(c);
                out.push('\n');
                out.push_str(&"  ".repeat(depth));
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                out.push('\n');
                out.push_str(&"  ".repeat(depth));
                out.push(c);
            }
            ',' => {
                out.push(c);
                out.push('\n');
                out.push_str(&"  ".repeat(depth));
            }
            ':' => {
                out.push(c);
                out.push(' ');
            }
            _ => out.push(c),
        }
    }
    out
}

/// Return the keys of the object stored under `field` in `raw` compact
/// JSON, in emission order.
pub(crate) fn object_key_order(raw: &str, field: &str) -> Vec<String> {
    let marker = format!("\"{field}\":{{");
    let Some(start) = raw.find(&marker) else {
        return Vec::new();
    };
    let mut keys = Vec::new();
    let bytes = raw.as_bytes();
    let mut i = start + marker.len();
    let mut depth = 1usize;
    let mut in_string = false;
    let mut escaped = false;
    let mut current = String::new();
    let mut expecting_key = true;
    while i < bytes.len() && depth > 0 {
        let c = bytes[i] as char;
        if in_string {
            if escaped {
                escaped = false;
                current.push(c);
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
                if expecting_key && depth == 1 {
                    keys.push(current.clone());
                    expecting_key = false;
                }
            } else {
                current.push(c);
            }
        } else {
            match c {
                '"' => {
                    in_string = true;
                    current.clear();
                }
                '{' | '[' => depth += 1,
                '}' | ']' => depth -= 1,
                ',' if depth == 1 => expecting_key = true,
                _ => {}
            }
        }
        i += 1;
    }
    keys
}
