//! Blast radius and activation.

pub fn escape(value: &str) -> String {
    // Per RFC 8259 §7, JSON strings must escape: `"`, `\`, and U+0000
    // through U+001F. The previous version only handled `"`, `\`, and
    // `\n`, which produced invalid JSON whenever input contained `\r`
    // (Windows line endings), `\t` (literal tabs in code), or any other
    // control character. The fixed version uses the named short escapes
    // for the common controls and a `\u00XX` fallback for the rest.
    //
    // Order matters: `\` must be replaced first so subsequent escapes
    // we INSERT (which contain `\`) aren't double-escaped.
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000C}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                // Other C0 controls — emit \uXXXX. Required for valid JSON.
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

pub(super) fn string(value: &str) -> String {
    format!("\"{}\"", escape(value))
}

pub(super) fn string_array(values: &[String]) -> String {
    format!(
        "[{}]",
        values
            .iter()
            .map(|value| string(value))
            .collect::<Vec<_>>()
            .join(",")
    )
}

pub fn string_list(items: &[String]) -> String {
    string_array(items)
}
