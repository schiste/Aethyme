//! Compacting and comparing text.

use super::*;

pub(super) fn scan_docs_config_files(
    repo: &Path,
    files: &[PathBuf],
    symbols: &[ScopedSymbol],
    usage: &mut [UsageEvidence],
    evidence_limit: usize,
    budget: &ScanBudget,
    degraded_reasons: &mut Vec<String>,
) {
    for path in files {
        if budget.expired() {
            degraded_reasons.push("budget_exceeded_during_docs_config_scan".to_string());
            break;
        }
        let relative = relative_path(repo, path);
        let Ok(content) = fs::read_to_string(path) else {
            degraded_reasons.push(format!("unreadable_docs_config_file:{relative}"));
            continue;
        };
        for (line_index, line) in content.lines().enumerate() {
            let line_number = line_index + 1;
            for (index, symbol) in symbols.iter().enumerate() {
                if usage[index].docs_config_references.len() >= evidence_limit {
                    continue;
                }
                if line.contains(&symbol.fact.name) || line.contains(&symbol.fact.qualified_name) {
                    usage[index].docs_config_references.insert(format!(
                        "doc_config:{relative}:{line_number}:{}",
                        compact_snippet(line)
                    ));
                }
            }
        }
    }
}

pub(super) fn matches_file_set(path: &Path, file_set: FileSet) -> bool {
    match file_set {
        FileSet::Source => has_extension(path, SOURCE_EXTENSIONS),
        FileSet::DocsConfig => {
            has_extension(path, DOC_EXTENSIONS) || has_extension(path, CONFIG_EXTENSIONS)
        }
    }
}

pub(super) fn has_extension(path: &Path, allowed: &[&str]) -> bool {
    let Some(extension) = path.extension().and_then(|value| value.to_str()) else {
        return false;
    };
    allowed
        .iter()
        .any(|allowed_extension| extension.eq_ignore_ascii_case(allowed_extension))
}
