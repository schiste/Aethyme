//! References in JavaScript and TypeScript.

use super::*;

mod collector;

pub(in crate::import_map) use collector::JsCollector;

fn js_source_type(path: &str) -> OxcSourceType {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".ts") || lower.ends_with(".mts") || lower.ends_with(".cts") {
        return OxcSourceType::default().with_typescript(true);
    }
    if lower.ends_with(".tsx") {
        return OxcSourceType::default()
            .with_typescript(true)
            .with_jsx(true);
    }
    let mut source = OxcSourceType::default().with_jsx(true);
    if lower.ends_with(".cjs") {
        source = source.with_script(true);
    }
    source
}

pub(in crate::import_map) fn string_of(expression: &Expression<'_>) -> Option<String> {
    match expression.without_parentheses() {
        Expression::StringLiteral(literal) => Some(literal.value.as_str().to_string()),
        Expression::TemplateLiteral(template)
            if template.expressions.is_empty() && template.quasis.len() == 1 =>
        {
            template.quasis[0]
                .value
                .cooked
                .as_ref()
                .map(|cooked| cooked.as_str().to_string())
        }
        _ => None,
    }
}

pub(in crate::import_map) fn first_string_argument(call: &CallExpression<'_>) -> Option<String> {
    match call.arguments.first()? {
        Argument::SpreadElement(_) => None,
        argument => argument.as_expression().and_then(string_of),
    }
}

pub(in crate::import_map) fn extract_js(path: &str, text: &str) -> Vec<RawRef> {
    // Files with none of these words cannot hold a reference we extract.
    if !(text.contains("import")
        || text.contains("export")
        || text.contains("require")
        || mentions_data_extension(text))
    {
        return Vec::new();
    }
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, text, js_source_type(path)).parse();
    let mut refs = Vec::new();
    let mut exported_locals: HashSet<String> = HashSet::new();
    let mut imports: Vec<(usize, Vec<String>)> = Vec::new();
    for statement in &parsed.program.body {
        match statement {
            Statement::ImportDeclaration(import) => {
                let kind = if import.import_kind.is_type() {
                    EdgeKind::TypeImport
                } else {
                    EdgeKind::Import
                };
                let locals: Vec<String> = import
                    .specifiers
                    .iter()
                    .flatten()
                    .map(|specifier| match specifier {
                        ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => {
                            s.local.name.as_str().to_string()
                        }
                        ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => {
                            s.local.name.as_str().to_string()
                        }
                        ImportDeclarationSpecifier::ImportSpecifier(s) => {
                            s.local.name.as_str().to_string()
                        }
                    })
                    .collect();
                push_ref(&mut refs, kind, import.source.value.as_str(), Vec::new());
                imports.push((refs.len(), locals));
            }
            Statement::ExportAllDeclaration(export) => {
                let kind = if export.export_kind.is_type() {
                    EdgeKind::TypeImport
                } else {
                    EdgeKind::Reexport
                };
                push_ref(&mut refs, kind, export.source.value.as_str(), Vec::new());
            }
            Statement::ExportNamedDeclaration(export) => match &export.source {
                Some(source) => {
                    let kind = if export.export_kind.is_type() {
                        EdgeKind::TypeImport
                    } else {
                        EdgeKind::Reexport
                    };
                    push_ref(&mut refs, kind, source.value.as_str(), Vec::new());
                }
                None if export.declaration.is_none() => {
                    for specifier in &export.specifiers {
                        if let ModuleExportName::IdentifierReference(name) = &specifier.local {
                            exported_locals.insert(name.name.as_str().to_string());
                        }
                    }
                }
                None => {}
            },
            Statement::ExportDefaultDeclaration(export) => {
                if let Some(Expression::Identifier(name)) = export
                    .declaration
                    .as_expression()
                    .map(Expression::without_parentheses)
                {
                    exported_locals.insert(name.name.as_str().to_string());
                }
            }
            _ => {}
        }
    }
    // `import { A } from "./a"; export { A };` re-exports `./a`.
    if !exported_locals.is_empty() {
        for (after, locals) in &imports {
            if locals.iter().any(|local| exported_locals.contains(local))
                && let Some(reference) = refs.get_mut(after - 1)
                && reference.kind == EdgeKind::Import
            {
                reference.kind = EdgeKind::Reexport;
            }
        }
    }
    let mut collector = JsCollector { refs };
    collector.visit_program(&parsed.program);
    drop_duplicate_data_refs(&mut collector.refs);
    collector.refs
}
