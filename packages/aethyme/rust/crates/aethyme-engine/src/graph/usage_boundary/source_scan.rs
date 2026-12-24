//! Compacting and comparing text.

use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn scan_source_files(
    repo: &Path,
    boundary: &str,
    files: &[PathBuf],
    symbols: &[ScopedSymbol],
    usage: &mut [UsageEvidence],
    zone: ScanZone,
    evidence_limit: usize,
    budget: &ScanBudget,
    degraded_reasons: &mut Vec<String>,
) {
    for path in files {
        if budget.expired() {
            degraded_reasons.push(match zone {
                ScanZone::Internal => "budget_exceeded_during_internal_scan".to_string(),
                ScanZone::External => "budget_exceeded_during_external_scan".to_string(),
            });
            break;
        }
        let relative = relative_path(repo, path);
        if zone == ScanZone::External && is_inside_boundary(&relative, boundary) {
            continue;
        }
        let Ok(content) = fs::read_to_string(path) else {
            degraded_reasons.push(format!("unreadable_source_file:{relative}"));
            continue;
        };
        scan_source_content(&relative, &content, symbols, usage, zone, evidence_limit);
    }
}

fn scan_source_content(
    relative: &str,
    content: &str,
    symbols: &[ScopedSymbol],
    usage: &mut [UsageEvidence],
    zone: ScanZone,
    evidence_limit: usize,
) {
    for (line_index, line) in content.lines().enumerate() {
        let line_number = line_index + 1;
        let trimmed = strip_line_comment(line).trim().to_string();
        if trimmed.is_empty() || !trimmed.contains('(') {
            continue;
        }
        for (index, symbol) in symbols.iter().enumerate() {
            if symbol.fact.defined_in == relative && symbol.fact.line == line_number {
                continue;
            }
            if !source_line_calls_symbol(&trimmed, symbol) {
                continue;
            }
            let evidence = format!("{relative}:{line_number}:{}", compact_snippet(&trimmed));
            match zone {
                ScanZone::Internal => {
                    if usage[index].internal_callers.len() < evidence_limit {
                        usage[index].internal_callers.insert(evidence);
                    }
                }
                ScanZone::External => {
                    if usage[index].external_callers.len() < evidence_limit {
                        usage[index].external_callers.insert(evidence);
                    }
                }
            }
        }
    }
}
