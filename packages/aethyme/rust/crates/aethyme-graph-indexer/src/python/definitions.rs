//! Function, method and class nodes.

use super::*;

// ─── Helpers ─────────────────────────────────────────────────────────

pub(in crate::python) fn build_function(
    repo: &str,
    source_path: &str,
    f: &StmtFunctionDef,
    line_index: &LineIndex,
    is_top_level: bool,
) -> Result<Function, LanguageIndexError> {
    let name = f.name.as_str();
    let parameters = parameter_signatures(&f.parameters);
    let signature = synthesize_function_signature(name, &parameters, f.is_async);
    let source_range = range_to_source_range(f.range, line_index)?;
    let visibility = visibility_from_name(name);
    Function::new(
        repo,
        source_path,
        name,
        &signature,
        parameters,
        None, // return_type extraction deferred
        source_range,
        visibility,
        is_top_level,
    )
    .map_err(|e| LanguageIndexError::NodeConstruction {
        message: e.to_string(),
    })
}

pub(in crate::python) fn build_method(
    repo: &str,
    source_path: &str,
    m: &StmtFunctionDef,
    receiver_type: NodeId,
    line_index: &LineIndex,
) -> Result<Method, LanguageIndexError> {
    let name = m.name.as_str();
    let parameters = parameter_signatures(&m.parameters);
    let signature = synthesize_function_signature(name, &parameters, m.is_async);
    let source_range = range_to_source_range(m.range, line_index)?;
    let visibility = visibility_from_name(name);
    let is_static = m
        .decorator_list
        .iter()
        .any(|d| decorator_name(d) == Some("staticmethod"));
    // Heuristic: Python doesn't have explicit `virtual` like Java, so
    // we conservatively mark all methods as virtual (subclass can
    // override). is_static overrides this.
    let is_virtual = !is_static;
    Method::new(
        repo,
        source_path,
        name,
        &signature,
        parameters,
        None,
        source_range,
        visibility,
        receiver_type,
        is_static,
        is_virtual,
    )
    .map_err(|e| LanguageIndexError::NodeConstruction {
        message: e.to_string(),
    })
}

pub(in crate::python) fn build_class(
    repo: &str,
    source_path: &str,
    c: &StmtClassDef,
    line_index: &LineIndex,
) -> Result<Class, LanguageIndexError> {
    let name = c.name.as_str();
    let source_range = range_to_source_range(c.range, line_index)?;
    let visibility = visibility_from_name(name);
    Class::new(repo, source_path, name, source_range, visibility).map_err(|e| {
        LanguageIndexError::NodeConstruction {
            message: e.to_string(),
        }
    })
}
