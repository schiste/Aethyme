//! Property names, parameters and signatures.

use super::*;

// ─── Helpers ─────────────────────────────────────────────────────────

pub(in crate::typescript) fn property_key_name<'a>(key: &'a PropertyKey<'a>) -> Option<&'a str> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
        PropertyKey::StaticMemberExpression(_) => None,
        _ => match key.as_expression() {
            Some(Expression::StringLiteral(s)) => Some(s.value.as_str()),
            Some(Expression::Identifier(i)) => Some(i.name.as_str()),
            _ => None,
        },
    }
}

pub(in crate::typescript) fn parameter_signatures_for_function(
    f: &OxcFunction,
) -> Vec<ParameterSignature> {
    let mut out = Vec::new();
    for p in &f.params.items {
        let name = match &p.pattern {
            BindingPattern::BindingIdentifier(id) => id.name.as_str(),
            // Destructuring patterns — emit a placeholder. Faithful
            // reproduction is a future refinement.
            BindingPattern::ObjectPattern(_) => "<destructured>",
            BindingPattern::ArrayPattern(_) => "<destructured>",
            BindingPattern::AssignmentPattern(_) => "<default>",
        };
        // type_annotation lives on the FormalParameter in 0.125,
        // not on the BindingPattern.
        let type_str = p.type_annotation.as_ref().map(|_| "<annotated>".into());
        out.push(ParameterSignature {
            name: name.into(),
            type_str,
            default_value: None,
        });
    }
    out
}

pub(in crate::typescript) fn synthesize_function_signature(
    name: &str,
    parameters: &[ParameterSignature],
    is_async: bool,
) -> String {
    let prefix = if is_async {
        "async function"
    } else {
        "function"
    };
    let params_str = parameters
        .iter()
        .map(|p| {
            if let Some(ty) = &p.type_str {
                format!("{}: {ty}", p.name)
            } else {
                p.name.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("{prefix} {name}({params_str})")
}
