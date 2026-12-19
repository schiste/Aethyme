use super::*;

fn item(
    path: &str,
    kind: &'static str,
    start: usize,
    text: &str,
    owner: &Option<String>,
    historical: bool,
) -> Item {
    Item {
        kind,
        id: String::new(),
        title: path.to_owned(),
        path: path.into(),
        anchor: String::new(),
        start: start as u32,
        end: start as u32,
        historical,
        owner: owner.clone(),
        text: text.into(),
        references: references(text),
        fields: BTreeMap::new(),
    }
}

pub fn discover(path: &str, body: &str) -> Vec<Item> {
    parse(path, body, true)
}

/// Same heading and fence rules as discovery. Skip links and inventory rows
/// that the posting writer never stores.
pub fn index_sections(path: &str, body: &str) -> Vec<Item> {
    parse(path, body, false)
}

fn parse(path: &str, body: &str, details: bool) -> Vec<Item> {
    let lower = path.to_ascii_lowercase();
    let historical = lower
        .split('/')
        .any(|p| matches!(p, "archive" | "historical" | "migrations"))
        || body
            .lines()
            .take(16)
            .any(|s| s.trim().eq_ignore_ascii_case("scope: historical"));
    let owner = body
        .lines()
        .take(16)
        .find_map(|s| s.strip_prefix("Owner:").map(|s| s.trim().to_owned()));
    let code = [".rs", ".swift", ".py", ".go", ".ts", ".js"]
        .iter()
        .any(|ext| lower.ends_with(ext));
    let mut sections = Vec::new();
    let mut anchors = BTreeSet::new();
    let mut header = Vec::new();
    let mut fenced = false;
    let mut current: Option<Item> = None;
    for (i, line) in body.lines().enumerate() {
        let trimmed = line.trim();
        if code {
            let category = if trimmed.contains("include_str!")
                || trimmed.contains("help(")
                || trimmed.contains("usage:")
            {
                "help"
            } else if trimmed.starts_with("//") || trimmed.starts_with('#') {
                "comment"
            } else {
                continue;
            };
            sections.push(item(path, category, i + 1, line, &owner, historical));
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fenced = !fenced;
        }
        let heading = trimmed.trim_start_matches('#');
        if !fenced && trimmed.starts_with('#') && heading.starts_with(' ') {
            if let Some(old) = current.take() {
                sections.push(old);
            }
            let mut section = item(path, kind(&lower), i + 1, "", &owner, historical);
            section.title = heading.trim().to_owned();
            let base = section
                .title
                .to_lowercase()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join("-");
            section.anchor = base.clone();
            let mut n = 1;
            while !anchors.insert(section.anchor.clone()) {
                section.anchor = format!("{base}-{n}");
                n += 1;
            }
            current = Some(section);
        }
        if details && !fenced && trimmed.starts_with('|') {
            if let Some(row) = tables::row(
                &mut header,
                trimmed,
                item(path, "inventory", i + 1, line, &owner, historical),
            ) {
                sections.push(row);
            }
        } else {
            header.clear();
        }
        if current.is_none() && trimmed.is_empty() {
            continue;
        }
        let section =
            current.get_or_insert_with(|| item(path, kind(&lower), i + 1, "", &owner, historical));
        if !fenced && let Some(id) = trimmed.strip_prefix("ID:") {
            section.id = id.trim().into();
        }
        section.end = (i + 1) as u32;
        section.text.push_str(line);
        section.text.push('\n');
        if details && !fenced {
            section.references.extend(references(line));
        }
    }
    if let Some(section) = current {
        sections.push(section);
    }
    sections
}
