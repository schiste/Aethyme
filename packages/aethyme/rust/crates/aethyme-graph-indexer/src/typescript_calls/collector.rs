//! The visitor that collects call sites.

use super::*;

pub(in crate::typescript_calls) struct CallCollector<'line> {
    pub(in crate::typescript_calls) line_index: &'line LineIndex,
    pub(in crate::typescript_calls) calls: BTreeMap<String, Vec<EdgeSite>>,
}

impl<'a> Visit<'a> for CallCollector<'_> {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if let Some(target) = callee_name(&call.callee) {
            self.record(target, call.span.start as usize, "direct");
        }
        walk::walk_call_expression(self, call);
    }

    fn visit_new_expression(&mut self, call: &NewExpression<'a>) {
        if let Some(target) = callee_name(&call.callee) {
            self.record(target, call.span.start as usize, "constructor");
        }
        walk::walk_new_expression(self, call);
    }

    fn visit_function(&mut self, _function: &Function<'a>, _flags: ScopeFlags) {}

    fn visit_arrow_function_expression(&mut self, _function: &ArrowFunctionExpression<'a>) {}

    fn visit_class(&mut self, _class: &Class<'a>) {}
}
