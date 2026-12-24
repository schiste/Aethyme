//! Runtime imports of JavaScript and TypeScript sources.

use super::{children, resolve, text, unquote};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use tree_sitter::Node;

pub(super) fn add_js(
    node: Node<'_>,
    source: &str,
    file: &Path,
    known: &BTreeSet<PathBuf>,
    aliases: &BTreeMap<String, String>,
    edges: &mut BTreeSet<PathBuf>,
    incomplete: &mut Vec<String>,
) {
    let kind = node.kind();
    let mut module = None;
    if matches!(kind, "import_statement" | "export_statement") {
        let raw = text(node, source).trim_start();
        if raw.starts_with("import type ") || raw.starts_with("export type ") {
            return;
        }
        module = node.child_by_field_name("source");
        // A list made entirely of type specifiers does not add a runtime edge.
        if module.is_some()
            && (raw.starts_with("import {") || raw.starts_with("export {"))
            && let Some((_, rest)) = raw.split_once('{')
            && let Some((list, _)) = rest.split_once('}')
            && !list.trim().is_empty()
            && list.split(',').all(|s| s.trim().starts_with("type "))
        {
            return;
        }
    } else if kind == "call_expression" {
        let func = node
            .child_by_field_name("function")
            .map(|n| text(n, source));
        if matches!(func, Some("require" | "import")) {
            module = node
                .child_by_field_name("arguments")
                .and_then(|n| children(n).into_iter().next());
            if module.is_none() || module.and_then(|n| unquote(text(n, source))).is_none() {
                incomplete.push(format!(
                    "{}: dynamic import cannot be resolved",
                    file.display()
                ));
            }
        }
    }
    if let Some(module) = module
        && let Some(spec) = unquote(text(module, source))
    {
        if spec.starts_with('.') {
            match resolve(&file.parent().unwrap_or(Path::new("")).join(spec), known) {
                Some(target) if target != file => {
                    edges.insert(target);
                }
                Some(_) => (),
                None => incomplete.push(format!(
                    "{}: unresolved relative import {spec}",
                    file.display()
                )),
            }
        } else if let Some((prefix, target)) = aliases
            .iter()
            .filter(|(prefix, _)| spec.starts_with(prefix.as_str()))
            .max_by_key(|(prefix, _)| prefix.len())
        {
            match resolve(&Path::new(target).join(&spec[prefix.len()..]), known) {
                Some(target) if target != file => {
                    edges.insert(target);
                }
                Some(_) => (),
                None => incomplete.push(format!(
                    "{}: unresolved mapped alias {spec}",
                    file.display()
                )),
            }
        } else if !spec.starts_with("node:") {
            // Bare names can be workspace packages or tsconfig aliases; assuming
            // all of them external would create false passes.
            incomplete.push(format!(
                "{}: unresolved package or alias {spec}",
                file.display()
            ));
        }
    }
    for child in children(node) {
        add_js(child, source, file, known, aliases, edges, incomplete);
    }
}
