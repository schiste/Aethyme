//! The visitor that collects them.

use super::*;

pub(in crate::import_map) struct JsCollector {
    pub(in crate::import_map) refs: Vec<RawRef>,
}

impl<'a> Visit<'a> for JsCollector {
    fn visit_string_literal(&mut self, literal: &StringLiteral<'a>) {
        push_data_literal(&mut self.refs, literal.value.as_str());
    }

    fn visit_template_literal(&mut self, template: &TemplateLiteral<'a>) {
        if template.expressions.is_empty()
            && template.quasis.len() == 1
            && let Some(cooked) = &template.quasis[0].value.cooked
        {
            push_data_literal(&mut self.refs, cooked.as_str());
        }
        walk::walk_template_literal(self, template);
    }

    fn visit_import_expression(&mut self, expression: &ImportExpression<'a>) {
        if let Some(spec) = string_of(&expression.source) {
            push_ref(&mut self.refs, EdgeKind::Dynamic, &spec, Vec::new());
        }
        walk::walk_import_expression(self, expression);
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        match call.callee.without_parentheses() {
            Expression::Identifier(identifier) if identifier.name.as_str() == "require" => {
                if let Some(spec) = first_string_argument(call) {
                    push_ref(&mut self.refs, EdgeKind::Import, &spec, Vec::new());
                }
            }
            Expression::StaticMemberExpression(member) => {
                let object = match member.object.without_parentheses() {
                    Expression::Identifier(identifier) => identifier.name.as_str(),
                    _ => "",
                };
                if matches!(object, "vi" | "jest" | "vitest")
                    && matches!(
                        member.property.name.as_str(),
                        "mock"
                            | "doMock"
                            | "unmock"
                            | "importActual"
                            | "importMock"
                            | "requireActual"
                            | "requireMock"
                    )
                    && let Some(spec) = first_string_argument(call)
                {
                    push_ref(&mut self.refs, EdgeKind::Mock, &spec, Vec::new());
                }
            }
            _ => {}
        }
        walk::walk_call_expression(self, call);
    }
}
