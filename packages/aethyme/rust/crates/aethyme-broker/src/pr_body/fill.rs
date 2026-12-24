//! Filling a repository template.

use super::*;

#[derive(Clone, Copy, PartialEq)]
enum Slot {
    Summary,
    Validation,
    Contract,
}

fn heading_slot(line: &str) -> Option<Slot> {
    let text = line.trim_start().strip_prefix('#')?;
    let text = text.trim_start_matches('#').trim().to_ascii_lowercase();
    if text.contains("contract") {
        Some(Slot::Contract)
    } else if [
        "summary",
        "description",
        "overview",
        "what",
        "why",
        "changes",
    ]
    .iter()
    .any(|word| text.contains(word))
    {
        Some(Slot::Summary)
    } else if ["test", "validation", "verification"]
        .iter()
        .any(|word| text.contains(word))
    {
        Some(Slot::Validation)
    } else {
        None
    }
}

/// Tick the template's `- [ ] **<label>**` checkbox for each declared
/// contract decision, so a template-driven contract check sees it the same
/// way the verbatim line already says it.
fn tick_contract_boxes(template: &str, contract_lines: &[String]) -> String {
    let labels: Vec<String> = contract_lines
        .iter()
        .filter_map(|line| {
            let rest = line.get("contract decision:".len()..)?;
            line.to_ascii_lowercase()
                .starts_with("contract decision:")
                .then(|| {
                    rest.trim()
                        .split(|c: char| !(c.is_ascii_alphabetic() || c == '-'))
                        .next()
                        .unwrap_or_default()
                        .to_ascii_lowercase()
                })
        })
        .filter(|label| !label.is_empty())
        .collect();
    template
        .lines()
        .map(|line| {
            let trimmed = line.trim_start();
            let ticked = labels.iter().any(|label| {
                trimmed
                    .to_ascii_lowercase()
                    .starts_with(&format!("- [ ] **{label}**"))
            });
            if ticked {
                line.replacen("- [ ]", "- [x]", 1)
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn fill_template(
    template: &str,
    summary: &str,
    validation: &str,
    contract_lines: &[String],
) -> String {
    let template = tick_contract_boxes(template, contract_lines);
    let contract = contract_lines.join("\n");
    let lines: Vec<&str> = template.lines().collect();
    let mut out: Vec<String> = Vec::new();
    let mut placed = [false; 3];
    let mut index = 0;
    while index < lines.len() {
        out.push(lines[index].to_string());
        let slot = heading_slot(lines[index]);
        index += 1;
        let Some(slot) = slot else { continue };
        let (text, done) = match slot {
            Slot::Summary => (summary, &mut placed[0]),
            Slot::Validation => (validation, &mut placed[1]),
            Slot::Contract => (contract.as_str(), &mut placed[2]),
        };
        if *done || text.is_empty() {
            continue;
        }
        // Past the blank lines and the guidance comment that follow the
        // heading, so the filled text reads after the instructions.
        while index < lines.len() && lines[index].trim().is_empty() {
            out.push(lines[index].to_string());
            index += 1;
        }
        if index < lines.len() && lines[index].trim_start().starts_with("<!--") {
            while index < lines.len() {
                let closes = lines[index].contains("-->");
                out.push(lines[index].to_string());
                index += 1;
                if closes {
                    break;
                }
            }
            out.push(String::new());
        }
        out.push(text.to_owned());
        out.push(String::new());
        *done = true;
    }
    let mut body = out.join("\n").trim_end().to_string();
    body.push_str("\n\n");
    // Text with no heading to sit under still reaches the reader, and the
    // contract line still reaches the check.
    let mut prefix = String::new();
    if !placed[0] && !summary.is_empty() {
        prefix.push_str(summary);
        prefix.push_str("\n\n");
    }
    if !placed[1] && !validation.is_empty() {
        body.push_str(&format!("Validation: {validation}\n\n"));
    }
    if !placed[2] && !contract.is_empty() {
        body.push_str(&contract);
        body.push_str("\n\n");
    }
    format!("{prefix}{body}")
}
