//! Placeholders for the collected calls.

use super::*;

/// Reduce an identifier or static member chain to the name understood by
/// the linker. Computed properties and instance-relative roots do not
/// identify a repository symbol without type/scope analysis.
pub(in crate::typescript_calls) fn callee_name(expression: &Expression<'_>) -> Option<String> {
    match expression.without_parentheses() {
        Expression::Identifier(identifier) => {
            let name = identifier.name.as_str();
            (!matches!(name, "this" | "super")).then(|| name.to_string())
        }
        Expression::StaticMemberExpression(member) => {
            let base = callee_name(&member.object)?;
            Some(format!("{base}.{}", member.property.name.as_str()))
        }
        _ => None,
    }
}

/// Emit one unresolved placeholder and Calls edge per syntactic target.
pub(crate) fn emit_call_placeholders(
    repo: &str,
    source_path: &str,
    caller_id: &NodeId,
    calls: BTreeMap<String, Vec<EdgeSite>>,
    nodes: &mut Vec<Node>,
    edges: &mut Vec<Edge>,
) -> Result<(), LanguageIndexError> {
    for (target, sites) in calls {
        let placeholder =
            UnresolvedSymbol::new(repo, source_path, &target, None, caller_id.clone()).map_err(
                |error| LanguageIndexError::NodeConstruction {
                    message: error.to_string(),
                },
            )?;
        let placeholder_id = placeholder.id().clone();
        nodes.push(Node::UnresolvedSymbol(placeholder));
        edges.push(
            Edge::new(
                caller_id.clone(),
                placeholder_id,
                EdgeAttributes::Calls,
                Source::Code,
                Confidence::from_milli(850).expect("850 is within confidence range"),
            )
            .with_sites(sites),
        );
    }
    Ok(())
}
