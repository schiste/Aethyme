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
    for record in result["moved"].as_array().into_iter().flatten() {
        lines.push(format!(
            "Moved: {} {} lines {}-{}, was {}-{}.",
            field(&record["id"]),
            field(&record["path"]),
            record["now"][0],
            record["now"][1],
            record["was"][0],
            record["was"][1]
        ));
    }
    for record in result["needs_decision"].as_array().into_iter().flatten() {
        let id = field(&record["id"]);
        lines.push(format!(
            "\nChanged, needs a decision (left as published): {id}\n  {} lines {}-{}, {}",
            field(&record["path"]),
            record["lines"][0],
            record["lines"][1],
            field(&record["why"])
        ));
        for (label, text) in [("published", &record["old"]), ("now", &record["new"])] {
            lines.push(format!("  {label}:"));
            lines.extend(field(text).lines().map(|line| format!("  | {line}")));
        }
        lines.push(format!(
            "  To quote these lines instead, fix first and last if needed and preview with `--refresh {id}`."
        ));
    }
    if let Some(left) = result["unreferenced_shards"].as_u64().filter(|n| *n > 0) {
        lines.push(format!(
            "{left} older shard files are no longer named by the manifest; they were left in place."
        ));
    }
    if result["digest"].is_null() {
        lines.push("\nNothing to publish until a record above is refreshed.".to_owned());
        return lines.join("\n");
    }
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
