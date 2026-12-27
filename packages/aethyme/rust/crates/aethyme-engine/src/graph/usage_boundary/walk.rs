//! Compacting and comparing text.

use super::*;

pub(super) fn class_kind(class: &ClassNode) -> Option<String> {
    let lower = class.signature.trim_start().to_ascii_lowercase();
    if lower.starts_with("interface ") {
        Some("interface".to_string())
    } else if lower.starts_with("trait ") {
        Some("trait".to_string())
    } else if lower.starts_with("class ") {
        Some("class".to_string())
    } else {
        None
    }
}

pub(super) fn collect_files(
    repo: &Path,
    root: &Path,
    file_set: FileSet,
    boundary: Option<&str>,
    budget: &ScanBudget,
    stats: &mut ScanStats,
    degraded_reasons: &mut Vec<String>,
) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    collect_files_inner(
        repo,
        root,
        file_set,
        boundary,
        budget,
        stats,
        degraded_reasons,
        &mut files,
    )?;
    files.sort_by(|left, right| {
        relative_path(repo, left)
            .cmp(&relative_path(repo, right))
            .then_with(|| left.cmp(right))
    });
    Ok(files)
}

#[allow(clippy::too_many_arguments)]
fn collect_files_inner(
    repo: &Path,
    root: &Path,
    file_set: FileSet,
    boundary: Option<&str>,
    budget: &ScanBudget,
    stats: &mut ScanStats,
    degraded_reasons: &mut Vec<String>,
    files: &mut Vec<PathBuf>,
) -> Result<(), String> {
    if budget.expired() {
        degraded_reasons.push("budget_exceeded_while_collecting_files".to_string());
        return Ok(());
    }
    if !root.exists() {
        degraded_reasons.push(format!("search_root_missing:{}", relative_path(repo, root)));
        return Ok(());
    }

    let entries = fs::read_dir(root)
        .map_err(|error| format!("failed to read directory {}: {error}", root.display()))?;
    for entry in entries {
        if budget.expired() {
            degraded_reasons.push("budget_exceeded_while_collecting_files".to_string());
            break;
        }
        let entry = entry.map_err(|error| error.to_string())?;
        let path = entry.path();
        let relative = relative_path(repo, &path);
        if path.is_dir() {
            if boundary.is_none() && is_excluded_relative_path(&relative) {
                continue;
            }
            collect_files_inner(
                repo,
                &path,
                file_set,
                boundary,
                budget,
                stats,
                degraded_reasons,
                files,
            )?;
            continue;
        }
        if !path.is_file() {
            continue;
        }
        if !matches_file_set(&path, file_set) {
            continue;
        }
        match file_set {
            FileSet::Source => stats.source_files += 1,
            FileSet::DocsConfig => {
                if has_extension(&path, DOC_EXTENSIONS) {
                    stats.docs += 1;
                } else {
                    stats.configs += 1;
                }
            }
        }
        files.push(path);
    }
    Ok(())
}
