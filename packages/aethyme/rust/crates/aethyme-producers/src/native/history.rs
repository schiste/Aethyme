//! Commit evidence is historical and cannot certify a passing run.
use super::{BTreeMap, Item, references};

pub fn extract(revision: &str, body: &str) -> Vec<Item> {
    let mut result: Vec<Item> = Vec::new();
    for (index, line) in body.lines().enumerate() {
        let heading = line
            .trim()
            .trim_start_matches('#')
            .trim()
            .trim_matches('*')
            .trim_end_matches(':');
        let kind = match heading.to_ascii_lowercase().as_str() {
            "problem" => "problem",
            "decision" => "decision",
            "rationale" => "rationale",
            "validation" => "validation",
            _ => "",
        };
        if !kind.is_empty() {
            let start = (index + 1) as u32;
            result.push(Item {
                kind,
                id: String::new(),
                title: heading.into(),
                path: format!("commit:{revision}"),
                anchor: format!("{kind}-{start}"),
                start,
                end: start,
                historical: true,
                owner: None,
                text: String::new(),
                references: Default::default(),
                fields: BTreeMap::new(),
            });
        } else if let Some(item) = result.last_mut() {
            item.text.push_str(line);
            item.text.push('\n');
            item.end = (index + 1) as u32;
            item.references.extend(references(line));
            for token in line.split_whitespace() {
                let id = token.trim_matches(|c: char| !c.is_alphanumeric() && c != '_' && c != '-');
                if id.split('_').count() >= 3
                    || id
                        .rsplit_once('-')
                        .is_some_and(|(prefix, n)| !prefix.is_empty() && n.parse::<u32>().is_ok())
                {
                    item.references.insert(id.into());
                }
            }
        }
    }
    result
}

#[cfg(test)]
#[test]
fn squash_keeps_sections_and_revision() {
    let rows = extract(
        "abc",
        "Problem\nwhy\nDecision:\nAPI-007 domain_area_0123456789 src/a.rs\nRationale\nfoo\nValidation\ntests/a.swift\n\n## Problem\nnext\n## Decision\nregistry.json",
    );
    assert_eq!(rows.len(), 6);
    assert!(rows.iter().all(|i| i.historical && i.path == "commit:abc"));
    assert!(rows[1].references.contains("API-007"));
    assert!(rows[3].references.contains("tests/a.swift"));
    assert_eq!(rows[5].start, 12);
}
