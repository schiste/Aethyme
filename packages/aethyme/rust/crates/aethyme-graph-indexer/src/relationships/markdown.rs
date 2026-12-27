//! References found in Markdown.

use super::*;

mod names;
mod references;
mod sections;

pub(in crate::relationships) use names::is_identifier;
pub(in crate::relationships) use names::qualified_ref;
pub(in crate::relationships) use references::doc_symbol_ref;
pub(in crate::relationships) use references::linked_symbol_ref;
pub(in crate::relationships) use sections::section_references;
pub(in crate::relationships) use sections::setext_heading;

pub(in crate::relationships) fn add_markdown(
    repo: &str,
    indexed: &IndexedFile,
    owner: &NodeId,
    content: &str,
    pending: &mut PendingNonCode,
) {
    let lines: Vec<&str> = content.lines().collect();
    let headings = markdown_headings(&lines);
    for (index, heading) in headings.iter().enumerate() {
        let end = headings
            .get(index + 1)
            .map_or(lines.len() as u32, |next| next.line.saturating_sub(1))
            .max(heading.line);
        let Ok(range) = SourceRange::new(heading.line, end) else {
            continue;
        };
        let Ok(section) = DocSection::new(
            repo,
            &indexed.source_path,
            &heading.title,
            range,
            owner.clone(),
        ) else {
            continue;
        };
        let section_id = section.id().clone();
        pending.nodes.push(Node::DocSection(section));
        pending.edges.push(Edge::new(
            owner.clone(),
            section_id.clone(),
            EdgeAttributes::Contains,
            Source::Structure,
            Confidence::FULL,
        ));
        for target in section_references(&lines, heading.line, end, &indexed.source_path) {
            pending.references.push(PendingReference {
                source: section_id.clone(),
                target,
                attributes: EdgeAttributes::Documents,
            });
        }
    }
}

pub(in crate::relationships) fn markdown_headings(lines: &[&str]) -> Vec<Heading> {
    let mut headings = Vec::new();
    let mut fence = None;
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index].trim_start();
        if let Some(marker) = fence_marker(line) {
            if fence == Some(marker) {
                fence = None;
            } else if fence.is_none() {
                fence = Some(marker);
            }
            index += 1;
            continue;
        }
        if fence.is_some() {
            index += 1;
            continue;
        }
        if let Some(title) = atx_heading(line) {
            headings.push(Heading {
                line: (index + 1) as u32,
                title,
            });
            index += 1;
            continue;
        }
        if index + 1 < lines.len()
            && !line.trim().is_empty()
            && let Some(title) = setext_heading(line, lines[index + 1].trim())
        {
            headings.push(Heading {
                line: (index + 1) as u32,
                title,
            });
            index += 2;
            continue;
        }
        index += 1;
    }
    headings
}

pub(in crate::relationships) fn fence_marker(line: &str) -> Option<char> {
    let marker = line.chars().next()?;
    if marker != '\x60' && marker != '~' {
        return None;
    }
    (line
        .chars()
        .take_while(|character| *character == marker)
        .count()
        >= 3)
        .then_some(marker)
}

fn atx_heading(line: &str) -> Option<String> {
    let level = line
        .chars()
        .take_while(|character| *character == '#')
        .count();
    if level == 0 || level > 6 {
        return None;
    }
    let rest = line.get(level..)?;
    if !rest.chars().next().is_some_and(char::is_whitespace) {
        return None;
    }
    let title = rest.trim().trim_end_matches('#').trim();
    (!title.is_empty()).then(|| title.to_owned())
}
