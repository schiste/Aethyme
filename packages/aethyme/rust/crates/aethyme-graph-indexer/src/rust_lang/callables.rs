//! Function and method nodes.

use super::*;

// ─── Builders ────────────────────────────────────────────────────────

pub(in crate::rust_lang) fn build_function(
    repo: &str,
    source_path: &str,
    f: &ast::Fn,
    line_index: &LineIndex,
    is_top_level: bool,
) -> Result<Option<SchemaFunction>, LanguageIndexError> {
    let Some(name) = f.name() else {
        return Ok(None);
    };
    let parameters = parameter_signatures(f);
    let is_async = f.async_token().is_some();
    let signature = synthesize_function_signature(name.text().as_ref(), &parameters, is_async);
    let source_range = node_range(f.syntax(), line_index)?;
    let visibility = visibility_from_rust(f.visibility());
    SchemaFunction::new(
        repo,
        source_path,
        name.text().as_ref(),
        &signature,
        parameters,
        None,
        source_range,
        visibility,
        is_top_level,
    )
    .map(Some)
    .map_err(node_construction_err)
}

pub(in crate::rust_lang) fn build_method_for_trait(
    repo: &str,
    source_path: &str,
    f: &ast::Fn,
    receiver_type: NodeId,
    line_index: &LineIndex,
) -> Result<Option<Method>, LanguageIndexError> {
    let Some(name) = f.name() else {
        return Ok(None);
    };
    let parameters = parameter_signatures(f);
    let is_async = f.async_token().is_some();
    let signature = synthesize_function_signature(name.text().as_ref(), &parameters, is_async);
    let source_range = node_range(f.syntax(), line_index)?;
    let visibility = visibility_from_rust(f.visibility());
    // Trait method without a body is the abstract/default-method
    // pattern in Rust. Mark all trait methods as is_virtual=true;
    // is_static for trait methods is determined by whether the
    // first param is `self` (we approximate via param_list).
    let is_static = !has_self_param(f);
    Method::new(
        repo,
        source_path,
        name.text().as_ref(),
        &signature,
        parameters,
        None,
        source_range,
        visibility,
        receiver_type,
        is_static,
        true,
    )
    .map(Some)
    .map_err(node_construction_err)
}

// ─── Helpers ─────────────────────────────────────────────────────────

fn parameter_signatures(f: &ast::Fn) -> Vec<ParameterSignature> {
    let mut out = Vec::new();
    let Some(params) = f.param_list() else {
        return out;
    };
    // Include self_param as the first parameter when present, to keep
    // the signature recognizable. Its name is always "self".
    if let Some(_self_param) = params.self_param() {
        out.push(ParameterSignature {
            name: "self".into(),
            type_str: None,
            default_value: None,
        });
    }
    for p in params.params() {
        let name = p
            .pat()
            .map(|pat| pat.syntax().text().to_string())
            .unwrap_or_else(|| "<unnamed>".to_string());
        let type_str = p.ty().map(|t| Box::from(t.syntax().text().to_string()));
        out.push(ParameterSignature {
            name: name.into(),
            type_str,
            default_value: None,
        });
    }
    out
}

fn has_self_param(f: &ast::Fn) -> bool {
    f.param_list().and_then(|p| p.self_param()).is_some()
}
