//! Compacting and comparing text.

use super::*;

pub(super) fn collect_scope_symbols(
    repo: &Path,
    scope: &str,
    scope_files: &[PathBuf],
    include_methods: bool,
    budget: &ScanBudget,
    degraded_reasons: &mut Vec<String>,
) -> Vec<ScopedSymbol> {
    let mut symbols = Vec::new();
    for path in scope_files {
        if budget.expired() {
            degraded_reasons.push("budget_exceeded_while_extracting_scope_symbols".to_string());
            break;
        }
        let Ok(content) = fs::read_to_string(path) else {
            degraded_reasons.push(format!(
                "unreadable_source_file:{}",
                relative_path(repo, path)
            ));
            continue;
        };
        symbols.extend(extract_php_symbols(
            repo,
            scope,
            path,
            &content,
            include_methods,
        ));
    }
    symbols.sort_by(|left, right| {
        left.fact
            .defined_in
            .cmp(&right.fact.defined_in)
            .then_with(|| left.fact.line.cmp(&right.fact.line))
            .then_with(|| left.fact.name.cmp(&right.fact.name))
    });
    symbols
}

fn extract_php_symbols(
    repo: &Path,
    scope: &str,
    path: &Path,
    content: &str,
    include_methods: bool,
) -> Vec<ScopedSymbol> {
    let relative = relative_path(repo, path);
    let mut symbols = Vec::new();
    let mut brace_depth = 0_i32;
    let mut current_class: Option<(String, String, i32)> = None;

    for (line_index, line) in content.lines().enumerate() {
        let line_number = line_index + 1;
        let code = strip_line_comment(line);
        let trimmed = code.trim_start();
        let depth_before = brace_depth;

        if let Some((kind, name)) = php_type_declaration(trimmed) {
            let class_depth = depth_before + 1;
            current_class = Some((kind, name, class_depth));
        }

        if let Some(name) = php_function_name(trimmed) {
            if is_ignored_symbol_name(&name) {
                brace_depth = update_brace_depth(brace_depth, trimmed);
                if current_class
                    .as_ref()
                    .is_some_and(|(_, _, class_depth)| brace_depth < *class_depth)
                {
                    current_class = None;
                }
                continue;
            }
            if let Some((class_kind, class_name, _class_depth)) = current_class.as_ref() {
                if include_methods && is_public_php_method(trimmed) {
                    symbols.push(ScopedSymbol {
                        fact: FunctionFact {
                            id: format!("fn:{relative}:{name}:{line_number}"),
                            name: name.clone(),
                            qualified_name: format!("{class_name}::{name}"),
                            defined_in: relative.clone(),
                            line: line_number,
                            language: "php".to_string(),
                            parent_class: Some(class_name.clone()),
                            exposure_kind: ExposureKind::PublicMethod,
                        },
                        class_kind: Some(class_kind.clone()),
                    });
                }
            } else if is_exported_top_level_function(trimmed) {
                symbols.push(ScopedSymbol {
                    fact: FunctionFact {
                        id: format!("fn:{relative}:{name}:{line_number}"),
                        name: name.clone(),
                        qualified_name: name,
                        defined_in: relative.clone(),
                        line: line_number,
                        language: "php".to_string(),
                        parent_class: None,
                        exposure_kind: ExposureKind::ExportedTopLevel,
                    },
                    class_kind: None,
                });
            }
        }

        brace_depth = update_brace_depth(brace_depth, trimmed);
        if current_class
            .as_ref()
            .is_some_and(|(_, _, class_depth)| brace_depth < *class_depth)
        {
            current_class = None;
        }
    }

    if symbols.is_empty() && relative.starts_with(scope) {
        // No-op branch kept explicit: this analyzer only emits public functions.
    }
    symbols
}
