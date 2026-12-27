//! Runtime imports of Python sources.

use super::{children, resolve, text};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use tree_sitter::Node;

pub(super) fn add_python(
    node: Node<'_>,
    source: &str,
    file: &Path,
    known: &BTreeSet<PathBuf>,
    edges: &mut BTreeSet<PathBuf>,
    incomplete: &mut Vec<String>,
    type_only: bool,
) {
    if matches!(node.kind(), "function_definition" | "lambda") {
        return;
    }
    if node.kind() == "if_statement" {
        let condition = node
            .child_by_field_name("condition")
            .map(|n| text(n, source))
            .unwrap_or("");
        let is_type = condition == "TYPE_CHECKING" || condition.ends_with(".TYPE_CHECKING");
        for child in children(node) {
            let only = type_only
                || (is_type
                    && child.kind() == "block"
                    && node.child_by_field_name("consequence") == Some(child));
            add_python(child, source, file, known, edges, incomplete, only);
        }
        return;
    }
    if !type_only && node.kind() == "call" {
        let function = node
            .child_by_field_name("function")
            .map(|n| text(n, source))
            .unwrap_or("");
        if function == "__import__" || function == "importlib.import_module" {
            incomplete.push(format!(
                "{}: dynamic Python import cannot be resolved",
                file.display()
            ));
        }
    }
    if !type_only && matches!(node.kind(), "import_statement" | "import_from_statement") {
        let raw = text(node, source);
        if node.kind() == "import_statement" && raw.contains(',') {
            incomplete.push(format!(
                "{}: multiple Python imports require resolution",
                file.display()
            ));
        }
        let module = if let Some(rest) = raw.strip_prefix("from ") {
            rest.split_whitespace().next().unwrap_or("")
        } else {
            raw.strip_prefix("import ")
                .unwrap_or("")
                .split(',')
                .next()
                .unwrap_or("")
                .split_whitespace()
                .next()
                .unwrap_or("")
        };
        let level = module.chars().take_while(|c| *c == '.').count();
        let suffix = module[level..].replace('.', "/");
        let mut bases = Vec::new();
        if level > 0 {
            let mut base = file.parent().unwrap_or(Path::new("")).to_path_buf();
            for _ in 1..level {
                if !base.pop() {
                    incomplete.push(format!(
                        "{}: invalid relative import {module}",
                        file.display()
                    ));
                    return;
                }
            }
            bases.push(base.join(&suffix));
        } else {
            bases.push(PathBuf::from(&suffix));
            bases.push(Path::new("backend").join(&suffix));
        }
        if node.kind() == "import_from_statement"
            && let Some((_, names)) = raw.split_once(" import ")
        {
            for name in names.trim_matches(|c| c == '(' || c == ')').split(',') {
                let name = name.split_whitespace().next().unwrap_or("");
                if name == "*" {
                    continue;
                }
                for base in &bases {
                    if let Some(target) = resolve(&base.join(name), known)
                        && target != file
                    {
                        edges.insert(target);
                    }
                }
            }
        }
        let target = bases.iter().find_map(|p| resolve(p, known));
        if let Some(target) = target {
            if target != file {
                edges.insert(target);
            }
        } else if level > 0 {
            incomplete.push(format!(
                "{}: unresolved relative import {module}",
                file.display()
            ));
        } else if !module.is_empty() {
            incomplete.push(format!(
                "{}: unresolved Python module {module}",
                file.display()
            ));
        }
        return;
    }
    for child in children(node) {
        add_python(child, source, file, known, edges, incomplete, type_only);
    }
}
