//! Placeholders for imports.

use super::*;

// ─── Imports (Phase 4.6 stage 1) ─────────────────────────────────────
//
// For each ES module import declaration we emit one
// `UnresolvedSymbol` placeholder per imported binding name plus a
// corresponding `Imports` edge from the file node. The linker pass
// (Phase 4.5) resolves these when both ends of the import live in
// this repo.
//
//   `import "side-effect-module";`       → name="side-effect-module",
//                                          import_path="side-effect-module",
//                                          is_namespace=true (one placeholder)
//   `import foo from "react";`           → name="foo",
//                                          import_path="react",
//                                          is_default=true
//   `import * as ns from "./util";`      → name="ns",
//                                          import_path="./util",
//                                          is_namespace=true
//   `import { x } from "./util";`        → name="x",
//                                          import_path="./util::x",
//                                          is_named=true
//   `import { x as y } from "./util";`   → name="y",
//                                          import_path="./util::x",
//                                          is_named=true
//
// The `import_path` carries the module specifier joined to the
// imported name by `::` rather than `.`. `::` is illegal in both
// JS identifiers and ES module specifiers, so a future linker that
// splits `import_path` to recover (module, symbol) has an
// unambiguous separator. The `.` separator that Python uses is
// fine for Python's dotted module paths but would conflate with
// scoped package names and identifiers containing dots in JS
// land.
//
// Relative TypeScript imports resolve against the importing file, with
// extensionless and index module lookup handled by the linker.
// Package aliases and external modules remain unresolved. The stage-1
// placeholders still pin the intent of each import into the graph.

pub(in crate::typescript) fn emit_ts_import_placeholders(
    repo: &str,
    source_path: &str,
    file_id: &NodeId,
    imp: &ImportDeclaration,
    nodes: &mut Vec<Node>,
    edges: &mut Vec<Edge>,
) -> Result<(), LanguageIndexError> {
    let source = imp.source.value.as_str();
    let Some(specifiers) = &imp.specifiers else {
        // `import "side-effect-module";` — no local bindings; the
        // file is pulling the module in for side effects only. We
        // emit a single placeholder named after the module so the
        // import statement is still discoverable in the graph.
        let placeholder = UnresolvedSymbol::new(
            repo,
            source_path,
            source,
            Some(NodeKind::Module),
            file_id.clone(),
        )
        .map_err(node_construction_err)?;
        let id = placeholder.id().clone();
        nodes.push(Node::UnresolvedSymbol(placeholder));
        edges.push(Edge::new(
            file_id.clone(),
            id,
            EdgeAttributes::Imports {
                import_path: source.into(),
                is_namespace: true,
                is_default: false,
                is_named: false,
            },
            Source::Structure,
            Confidence::FULL,
        ));
        return Ok(());
    };

    for spec in specifiers {
        let (binding, expected_kind, is_namespace, is_default, is_named, path_suffix) = match spec {
            ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => (
                s.local.name.as_str().to_string(),
                None, // default export can be anything
                false,
                true,
                false,
                None,
            ),
            ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => (
                s.local.name.as_str().to_string(),
                Some(NodeKind::Module),
                true,
                false,
                false,
                None,
            ),
            ImportDeclarationSpecifier::ImportSpecifier(s) => {
                let imported_name = match &s.imported {
                    ModuleExportName::IdentifierName(n) => n.name.as_str(),
                    ModuleExportName::IdentifierReference(n) => n.name.as_str(),
                    ModuleExportName::StringLiteral(sl) => sl.value.as_str(),
                };
                (
                    s.local.name.as_str().to_string(),
                    None,
                    false,
                    false,
                    true,
                    Some(imported_name.to_string()),
                )
            }
        };

        let import_path = match &path_suffix {
            Some(name) => format!("{source}::{name}"),
            None => source.to_string(),
        };
        let placeholder =
            UnresolvedSymbol::new(repo, source_path, &binding, expected_kind, file_id.clone())
                .map_err(node_construction_err)?;
        let id = placeholder.id().clone();
        nodes.push(Node::UnresolvedSymbol(placeholder));
        edges.push(Edge::new(
            file_id.clone(),
            id,
            EdgeAttributes::Imports {
                import_path: import_path.into(),
                is_namespace,
                is_default,
                is_named,
            },
            Source::Structure,
            Confidence::FULL,
        ));
    }
    Ok(())
}
