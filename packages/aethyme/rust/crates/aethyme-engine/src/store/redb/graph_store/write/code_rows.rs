//! Committing and rotating a session.

use super::*;

/// Insert (or overwrite) a function. Also indexes by file path and
/// ASCII-lowercased simple name.
pub fn insert_function(
    session: &mut IndexSession<'_>,
    function: &FunctionNode,
) -> Result<(), GraphStoreError> {
    session.insert_node(FUNCTIONS, function.id.as_str(), function)?;
    session.add_path_index(
        FUNCTIONS_BY_PATH,
        function.file_path.as_str(),
        function.id.as_str(),
    )?;
    session.add_path_index(
        NODES_BY_PATH,
        function.file_path.as_str(),
        function.id.as_str(),
    )?;
    let name_key = symbol_index_key(function.name.as_str());
    session.add_symbol_index(&name_key, function.id.as_str())?;
    for component in symbol_components(function.name.as_str()) {
        session.add_symbol_component_index(&component, function.id.as_str())?;
    }
    for component in symbol_components(function.file_path.as_str()) {
        session.add_symbol_path_component_index(&component, function.id.as_str())?;
    }
    Ok(())
}

/// Insert (or overwrite) a class-like symbol. Also indexes by file path and
/// ASCII-lowercased simple name.
pub fn insert_class(
    session: &mut IndexSession<'_>,
    class: &ClassNode,
) -> Result<(), GraphStoreError> {
    session.insert_node(CLASSES, class.id.as_str(), class)?;
    session.add_path_index(NODES_BY_PATH, class.file_path.as_str(), class.id.as_str())?;
    let name_key = symbol_index_key(class.name.as_str());
    session.add_symbol_index(&name_key, class.id.as_str())?;
    for component in symbol_components(class.name.as_str()) {
        session.add_symbol_component_index(&component, class.id.as_str())?;
    }
    for component in symbol_components(class.file_path.as_str()) {
        session.add_symbol_path_component_index(&component, class.id.as_str())?;
    }
    Ok(())
}

/// Insert (or overwrite) a documentation node and index it by path.
pub fn insert_doc(session: &mut IndexSession<'_>, doc: &DocNode) -> Result<(), GraphStoreError> {
    session.insert_node(DOCS, &doc.id, doc)?;
    session.add_path_index(NODES_BY_PATH, &doc.path, &doc.id)?;
    Ok(())
}

/// Insert (or overwrite) a configuration node and index it by path.
pub fn insert_config(
    session: &mut IndexSession<'_>,
    config: &ConfigNode,
) -> Result<(), GraphStoreError> {
    session.insert_node(CONFIGS, &config.id, config)?;
    session.add_path_index(NODES_BY_PATH, &config.path, &config.id)?;
    Ok(())
}
