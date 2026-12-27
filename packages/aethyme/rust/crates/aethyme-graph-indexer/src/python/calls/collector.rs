//! The visitor that collects call sites.

use super::*;

pub(in crate::python) struct CallCollector<'idx> {
    pub(in crate::python) line_index: &'idx LineIndex,
    pub(in crate::python) calls: BTreeMap<String, Vec<EdgeSite>>,
}

impl<'ast, 'idx> Visitor<'ast> for CallCollector<'idx> {
    fn visit_stmt(&mut self, stmt: &'ast Stmt) {
        match stmt {
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
            _ => visitor::walk_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &'ast Expr) {
        if let Expr::Call(call) = expr
            && let Some(target_name) = call_target_name(&call.func)
        {
            let line = self
                .line_index
                .line_at(u32::from(call.range.start()) as usize);
            self.calls.entry(target_name).or_default().push(EdgeSite {
                line,
                is_in_branch: false,
                is_in_loop: false,
                kind_tag: "direct".into(),
            });
        }
        visitor::walk_expr(self, expr);
    }
}
