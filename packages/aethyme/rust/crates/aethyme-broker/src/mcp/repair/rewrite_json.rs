use super::*;

pub(super) fn find_json_server<'a>(root: &'a Node, location: &Location) -> Option<&'a Node> {
    let map = match &location.project {
        Some(project) => root
            .get("projects")?
            .value
            .get(project)?
            .value
            .get("mcpServers")?,
        None => root.get("mcpServers")?,
    };
    map.value.get(&location.server).map(|member| &member.value)
}

pub(super) fn rewrite_json(
    text: &str,
    changes: &[Location],
    aethyme: &str,
) -> Result<String, String> {
    let root = json_document(text)?;
    let unit = json_span::indent_unit(text).to_string();
    // A file written with CRLF line ends keeps them.
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut edits = Vec::new();
    for location in changes {
        let server = find_json_server(&root, location).ok_or("a server entry disappeared")?;
        let command = server.get("command").ok_or("a server entry changed")?;
        let args = &location.new_args;
        edits.push(Edit {
            start: command.value.start,
            end: command.value.end,
            text: json_span::quote(aethyme),
        });
        let object_multiline = text[server.start..command.key_start].contains('\n');
        match server.get("args") {
            Some(existing) => {
                let multiline = text[existing.value.start..existing.value.end].contains('\n');
                let indent = json_span::line_indent(text, existing.key_start);
                edits.push(Edit {
                    start: existing.value.start,
                    end: existing.value.end,
                    text: json_span::render_string_array(args, multiline, indent, &unit, newline),
                });
            }
            None => {
                let indent = json_span::line_indent(text, command.key_start);
                let array =
                    json_span::render_string_array(args, object_multiline, indent, &unit, newline);
                let inserted = if object_multiline {
                    format!(",{newline}{indent}\"args\": {array}")
                } else {
                    format!(", \"args\": {array}")
                };
                edits.push(Edit {
                    start: command.value.end,
                    end: command.value.end,
                    text: inserted,
                });
            }
        }
    }
    json_span::apply(text, edits)
}
