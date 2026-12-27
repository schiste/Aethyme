//! Building the graph.

use super::*;

pub(super) fn schema_edge_to_model(
    edge: &aethyme_graph_schema::Edge,
    model_id_by_schema: &HashMap<String, String>,
) -> Edge {
    schema_edge_to_model_with_repo(edge, "", "", model_id_by_schema)
}

pub(super) fn schema_edge_to_model_with_repo(
    edge: &aethyme_graph_schema::Edge,
    schema_repo_id: &str,
    model_repo_id: &str,
    model_id_by_schema: &HashMap<String, String>,
) -> Edge {
    let from = schema_endpoint_to_model_id(
        edge.src_id().as_str(),
        schema_repo_id,
        model_repo_id,
        model_id_by_schema,
    );
    let to = schema_endpoint_to_model_id(
        edge.dst_id().as_str(),
        schema_repo_id,
        model_repo_id,
        model_id_by_schema,
    );
    Edge::new(
        &from,
        &to,
        schema_edge_kind_to_model(edge.kind()),
        edge.confidence().as_milli(),
        edge.source().name(),
    )
}

fn schema_endpoint_to_model_id(
    schema_id: &str,
    schema_repo_id: &str,
    model_repo_id: &str,
    model_id_by_schema: &HashMap<String, String>,
) -> String {
    if !schema_repo_id.is_empty() && schema_id == schema_repo_id {
        model_repo_id.to_string()
    } else {
        model_id_by_schema
            .get(schema_id)
            .cloned()
            .unwrap_or_else(|| schema_id.to_string())
    }
}

pub(super) fn schema_edge_kind_to_model(kind: SchemaEdgeKind) -> EdgeKind {
    match kind {
        SchemaEdgeKind::Contains => EdgeKind::Contains,
        SchemaEdgeKind::Defines => EdgeKind::Defines,
        SchemaEdgeKind::Imports => EdgeKind::Imports,
        SchemaEdgeKind::Calls => EdgeKind::Calls,
        SchemaEdgeKind::Configures => EdgeKind::Configures,
        SchemaEdgeKind::Documents => EdgeKind::Documents,
        SchemaEdgeKind::Authorizes => EdgeKind::Authorizes,
        SchemaEdgeKind::Exposes => EdgeKind::Exposes,
        SchemaEdgeKind::ForwardsTo => EdgeKind::ForwardsTo,
        SchemaEdgeKind::InstallsMiddleware => EdgeKind::InstallsMiddleware,
        SchemaEdgeKind::IssuesCredential => EdgeKind::IssuesCredential,
        SchemaEdgeKind::StoresCredential => EdgeKind::StoresCredential,
        SchemaEdgeKind::UsesCredential => EdgeKind::UsesCredential,
        SchemaEdgeKind::ValidatesCredential => EdgeKind::ValidatesCredential,
        SchemaEdgeKind::RewritesHeader => EdgeKind::RewritesHeader,
        SchemaEdgeKind::TestedBy => EdgeKind::TestedBy,
        // Keep this producer-to-subject relationship distinct so impact
        // consumers need not infer tests from path names.
        SchemaEdgeKind::Tests => EdgeKind::Tests,
        // These schema facts remain generic references in the runtime model;
        // no current consumer needs their individual semantics.
        SchemaEdgeKind::References
        | SchemaEdgeKind::Decides
        | SchemaEdgeKind::Deprecates
        | SchemaEdgeKind::Implements
        | SchemaEdgeKind::Inherits
        | SchemaEdgeKind::Mocks
        | SchemaEdgeKind::Reads
        | SchemaEdgeKind::Uses
        | SchemaEdgeKind::Writes => EdgeKind::References,
    }
}
