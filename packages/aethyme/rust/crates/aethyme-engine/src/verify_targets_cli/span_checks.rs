//! Reading input and options.

use super::*;

pub(super) fn matched_terms_in_span(lines: &[SourceLine], terms: &[String]) -> Vec<String> {
    let text = lines
        .iter()
        .map(|line| line.text.as_str())
        .collect::<Vec<_>>()
        .join("\n")
        .to_ascii_lowercase();
    terms
        .iter()
        .filter(|term| text.contains(&term.to_ascii_lowercase()))
        .take(12)
        .cloned()
        .collect()
}

pub(super) fn leading_spaces(line: &str) -> usize {
    line.chars().take_while(|ch| *ch == ' ').count()
}

pub(super) fn resolve_repo_path(repo: &Path, rel: &str) -> Option<PathBuf> {
    let rel_path = Path::new(rel);
    if rel_path.components().any(|component| {
        matches!(
            component,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    }) {
        return None;
    }
    if enters_private_directory(rel_path) {
        return None;
    }
    let full = repo.join(rel_path).canonicalize().ok()?;
    // Checked again on the resolved path: a link can lead into a directory
    // the requested path does not name.
    if enters_private_directory(full.strip_prefix(repo).ok()?) {
        return None;
    }
    Some(full)
}

fn enters_private_directory(relative: &Path) -> bool {
    relative.components().any(|component| {
        component
            .as_os_str()
            .to_str()
            .is_some_and(|part| matches!(part, ".aethyme" | ".chau7"))
    })
}
