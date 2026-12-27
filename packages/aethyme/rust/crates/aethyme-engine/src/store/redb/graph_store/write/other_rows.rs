//! Committing and rotating a session.

use super::*;

/// Insert (or overwrite) a Surface/Flow node. Also indexes by owning file path
/// and simple name so task anchors can find routes, middleware, workers, and
/// credential operations without scanning the full store.
pub fn insert_surface(
    session: &mut IndexSession<'_>,
    surface: &SurfaceNode,
) -> Result<(), GraphStoreError> {
    session.insert_node(SURFACES, surface.id.as_str(), surface)?;
    session.add_path_index(
        NODES_BY_PATH,
        surface.file_path.as_str(),
        surface.id.as_str(),
    )?;
    let name_key = symbol_index_key(surface.name.as_str());
    session.add_symbol_index(&name_key, surface.id.as_str())?;
    for component in symbol_components(surface.name.as_str()) {
        session.add_symbol_component_index(&component, surface.id.as_str())?;
    }
    for component in symbol_components(surface.detail.as_str()) {
        session.add_symbol_component_index(&component, surface.id.as_str())?;
    }
    for component in symbol_components(surface.file_path.as_str()) {
        session.add_symbol_path_component_index(&component, surface.id.as_str())?;
    }
    Ok(())
}

/// Insert (or overwrite) an unresolved/import placeholder and index it by the
/// source file path where the unresolved reference was observed.
pub fn insert_unresolved(
    session: &mut IndexSession<'_>,
    unresolved: &UnresolvedNode,
) -> Result<(), GraphStoreError> {
    session.insert_node(UNRESOLVED, unresolved.id.as_str(), unresolved)?;
    session.add_path_index(
        NODES_BY_PATH,
        unresolved.file_path.as_str(),
        unresolved.id.as_str(),
    )?;
    Ok(())
}

/// Insert one logical edge. Composes into `IndexSession::insert_edge` with
/// `Edge`'s fields unpacked.
pub fn insert_edge(session: &mut IndexSession<'_>, edge: &Edge) -> Result<(), GraphStoreError> {
    session.insert_edge(
        edge.from.as_str(),
        edge.to.as_str(),
        edge.kind.clone(),
        edge.confidence,
        edge.source.clone(),
    )
}

/// Insert a risk flag under its scope.
pub fn insert_risk(session: &mut IndexSession<'_>, risk: &RiskFlag) -> Result<(), GraphStoreError> {
    session.add_risk(&risk.scope, risk)
}
