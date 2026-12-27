//! Appending answers as Markdown.

use super::*;

pub(super) fn append_answer(markdown: &mut String, value: &str, render: Option<&str>) {
    if let Some(language) = render.map(str::trim).filter(|value| !value.is_empty()) {
        let fence = code_fence(value);
        writeln!(markdown, "{fence}{language}\n{value}\n{fence}\n")
            .expect("writing to String cannot fail");
    } else {
        markdown.push_str(value);
        markdown.push_str("\n\n");
    }
}

pub(super) fn append_unfilled(markdown: &mut String, id: &str, kind: IssueFormFieldKind) {
    let id = if id.is_empty() { "<missing id>" } else { id };
    writeln!(
        markdown,
        "> Unfilled: no allowlisted report value maps to `{id}` ({kind:?}).\n"
    )
    .expect("writing to String cannot fail");
}

pub(super) fn code_fence(value: &str) -> String {
    let longest = value
        .split(|character| character != '`')
        .map(str::len)
        .max()
        .unwrap_or(0);
    "`".repeat(longest.max(2) + 1)
}

pub(super) fn indent_markdown(value: &str, prefix: &str) -> String {
    value
        .lines()
        .map(|line| format!("{prefix}{line}"))
        .collect::<Vec<_>>()
        .join("\n")
}
