use super::*;

/// The whitespace that starts the line holding byte `at`.
pub fn line_indent(source: &str, at: usize) -> &str {
    let line_start = source[..at].rfind('\n').map_or(0, |index| index + 1);
    let line = &source[line_start..];
    let width = line
        .bytes()
        .take_while(|byte| *byte == b' ' || *byte == b'\t')
        .count();
    &line[..width]
}

/// The file's indentation unit: the leading whitespace of its first
/// indented line, else two spaces.
pub fn indent_unit(source: &str) -> &str {
    for line in source.lines() {
        let width = line
            .bytes()
            .take_while(|byte| *byte == b' ' || *byte == b'\t')
            .count();
        if width > 0 && width < line.len() {
            return &line[..width];
        }
    }
    "  "
}

/// `items` as a JSON array: on one line, or one item per line at
/// `indent + unit` with the closing bracket at `indent`.
pub fn render_string_array(
    items: &[String],
    multiline: bool,
    indent: &str,
    unit: &str,
    newline: &str,
) -> String {
    if items.is_empty() {
        return "[]".into();
    }
    let quoted: Vec<String> = items.iter().map(|item| quote(item)).collect();
    if !multiline {
        return format!("[{}]", quoted.join(", "));
    }
    let inner = format!("{indent}{unit}");
    let body: Vec<String> = quoted.iter().map(|item| format!("{inner}{item}")).collect();
    format!(
        "[{newline}{}{newline}{indent}]",
        body.join(&format!(",{newline}"))
    )
}
