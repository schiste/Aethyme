//! The statement and string visitors.

use super::*;

pub(in crate::import_map) struct PyCollector {
    pub(in crate::import_map) function_depth: u32,
    pub(in crate::import_map) refs: Vec<RawRef>,
}

impl<'a> StatementVisitor<'a> for PyCollector {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        let kind = if self.function_depth > 0 {
            EdgeKind::PyLocal
        } else {
            EdgeKind::Import
        };
        match stmt {
            Stmt::Import(StmtImport { names, .. }) => {
                for alias in names {
                    push_ref(&mut self.refs, kind, alias.name.as_str(), Vec::new());
                }
            }
            Stmt::ImportFrom(StmtImportFrom {
                module,
                names,
                level,
                ..
            }) => {
                let spec = format!(
                    "{}{}",
                    ".".repeat(*level as usize),
                    module.as_ref().map_or("", |module| module.as_str())
                );
                let imported: Vec<String> = names
                    .iter()
                    .map(|alias| alias.name.as_str())
                    .filter(|name| *name != "*")
                    .map(str::to_string)
                    .collect();
                push_ref(&mut self.refs, kind, &spec, imported);
            }
            Stmt::FunctionDef(_) => {
                self.function_depth += 1;
                walk_stmt(self, stmt);
                self.function_depth -= 1;
            }
            _ => walk_stmt(self, stmt),
        }
    }
}

/// String literals that name a data file.
pub(in crate::import_map) struct PyStrings {
    pub(in crate::import_map) refs: Vec<RawRef>,
}

impl<'a> ExprVisitor<'a> for PyStrings {
    fn visit_expr(&mut self, expr: &'a Expr) {
        if let Expr::StringLiteral(literal) = expr {
            push_data_literal(&mut self.refs, literal.value.to_str());
        }
        walk_expr(self, expr);
    }
}
