//! Module-level bindings and the names they use.

use super::*;

pub(in crate::python) fn build_global_from_assign(
    repo: &str,
    source_path: &str,
    a: &StmtAssign,
    line_index: &LineIndex,
) -> Result<Option<GlobalVariable>, LanguageIndexError> {
    // Only handle simple `NAME = ...` patterns. Tuple unpacking, attr
    // assignment, etc. are skipped in v1.
    let Some(name) = a.targets.first().and_then(expr_name) else {
        return Ok(None);
    };
    let source_range = range_to_source_range(a.range, line_index)?;
    GlobalVariable::new(repo, source_path, name, None, source_range)
        .map(Some)
        .map_err(|e| LanguageIndexError::NodeConstruction {
            message: e.to_string(),
        })
}

pub(in crate::python) fn build_global_from_ann_assign(
    repo: &str,
    source_path: &str,
    a: &StmtAnnAssign,
    line_index: &LineIndex,
) -> Result<Option<GlobalVariable>, LanguageIndexError> {
    let Some(name) = expr_name(&a.target) else {
        return Ok(None);
    };
    let source_range = range_to_source_range(a.range, line_index)?;
    GlobalVariable::new(repo, source_path, name, None, source_range)
        .map(Some)
        .map_err(|e| LanguageIndexError::NodeConstruction {
            message: e.to_string(),
        })
}

fn expr_name(expr: &ruff_python_ast::Expr) -> Option<&str> {
    if let ruff_python_ast::Expr::Name(n) = expr {
        Some(n.id.as_str())
    } else {
        None
    }
}

pub(in crate::python) fn decorator_name(d: &ruff_python_ast::Decorator) -> Option<&str> {
    // Best-effort: handle `@staticmethod` (bare name) — common cases.
    // Attribute-decorators like @some.module.thing are not unwrapped.
    if let ruff_python_ast::Expr::Name(n) = &d.expression {
        Some(n.id.as_str())
    } else {
        None
    }
}
