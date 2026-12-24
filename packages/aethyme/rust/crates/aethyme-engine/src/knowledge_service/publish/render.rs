//! What the agent reads before confirming: each changed passage and change.
use super::*;

pub(super) fn text(result: &Value) -> String {
    let field = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let changes: Vec<String> = result["diff"]
        .as_array()
        .into_iter()
        .flatten()
        .map(field)
        .collect();
    let preview = result["preview"] == true;
    let mut lines = vec![format!(
        "{} from commit {}. Uncommitted edits to notes are not included.",
        if preview {
            "Preview, nothing written. Quoted"
        } else {
            "Published. Quoted"
        },
        field(&result["commit"])
    )];
    let mut unchanged = 0;
    for extract in result["public_excerpts"].as_array().into_iter().flatten() {
        let id = field(&extract["id"]);
        if !changes.iter().any(|change| change.contains(&id)) {
            unchanged += 1;
            continue;
        }
        let source = &extract["source"];
        lines.push(format!(
            "\n{}\n  {id}\n  {} lines {}-{}",
            field(&extract["edition"]["title"]),
            field(&source["path"]),
            source["start_line"],
            source["end_line"]
        ));
        let body = field(&extract["edition"]["body"]);
        lines.extend(body.lines().map(|line| format!("  | {line}")));
    }
    lines.push(format!("\nChanges ({}):", changes.len()));
    lines.extend(changes.iter().map(|change| format!("  {change}")));
    lines.push(format!("Unchanged passages: {unchanged}."));
    lines.push(if preview {
        let digest = field(&result["digest"]);
        format!(
            "\nDigest: {digest}\nNext: check every quoted claim against the code, then run `aethyme knowledge publish --allow-write --confirm {digest}`."
        )
    } else {
        "\nNext: commit the catalogue with `git add -f .aethyme/knowledge`. The records are drafts; only the owner approves them.".to_owned()
    });
    lines.join("\n")
}
