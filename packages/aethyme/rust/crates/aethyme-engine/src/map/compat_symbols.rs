//! Building the graph.

use super::*;

pub(super) fn compatibility_symbols(
    classes: &[ClassNode],
    functions: &[FunctionNode],
) -> Vec<Symbol> {
    let mut symbols = Vec::with_capacity(classes.len() + functions.len());
    for class in classes {
        symbols.push(
            Symbol::new(
                class.name.clone(),
                SymbolKind::Class,
                class.file_path.clone(),
                class.line,
                class.signature.clone(),
            )
            .with_context(Some(class.language.clone()), class.area_id.clone()),
        );
    }
    for function in functions {
        symbols.push(
            Symbol::new(
                function.name.clone(),
                SymbolKind::Function,
                function.file_path.clone(),
                function.line,
                function.signature.clone(),
            )
            .with_context(Some(function.language.clone()), function.area_id.clone()),
        );
    }
    symbols
}

pub(super) fn compatibility_area_id(
    repo_name: &str,
    path: &str,
    top_level_dirs: &[String],
) -> Option<String> {
    let first = path.split('/').next()?;
    if top_level_dirs.iter().any(|dir| dir == first) {
        Some(format!("area:{repo_name}:{first}"))
    } else {
        None
    }
}
