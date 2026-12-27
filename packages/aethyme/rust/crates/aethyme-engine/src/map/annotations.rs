//! Building the graph.

use super::*;

pub(super) fn graph_annotations(map: &RepositoryMap) -> Vec<GraphAnnotation> {
    let mut annotations = Vec::new();
    let file_ids_by_path = map
        .files
        .iter()
        .map(|file| (file.path.as_str(), file.id.clone()))
        .collect::<HashMap<_, _>>();
    annotations.reserve(map.risk_flags.len() + map.docs.len() + map.configs.len());
    for risk in &map.risk_flags {
        if let Some(file_id) = file_ids_by_path.get(risk.scope.as_str()) {
            let (confidence, level_str) = match risk.level {
                RiskLevel::High => (1000, "high"),
                RiskLevel::Medium => (800, "medium"),
                RiskLevel::Low => (600, "low"),
            };
            annotations.push(GraphAnnotation {
                target_id: file_id.clone(),
                kind: "risk".to_string(),
                value: format!("{:?}", risk.area).to_ascii_lowercase(),
                confidence,
                source: "risk-overlay".to_string(),
                reason: format!("{} ({})", risk.reason, level_str),
            });
        }
    }
    for doc in &map.docs {
        annotations.push(GraphAnnotation {
            target_id: doc.id.clone(),
            kind: "doc_type".to_string(),
            value: doc.doc_type.clone(),
            confidence: 900,
            source: "docs".to_string(),
            reason: format!("documentation classified as {}", doc.doc_type),
        });
    }
    for config in &map.configs {
        annotations.push(GraphAnnotation {
            target_id: config.id.clone(),
            kind: "config_type".to_string(),
            value: config.config_type.clone(),
            confidence: 900,
            source: "config".to_string(),
            reason: format!("configuration classified as {}", config.config_type),
        });
    }
    for edge in &map.edges {
        if matches!(edge.kind, EdgeKind::EntrypointFor) {
            annotations.push(GraphAnnotation {
                target_id: edge.from.to_string(),
                kind: "navigation".to_string(),
                value: "entrypoint".to_string(),
                confidence: edge.confidence,
                source: edge.source.to_string(),
                reason: "edge inferred as navigation entrypoint".to_string(),
            });
        }
    }
    annotations.sort();
    annotations.dedup();
    annotations
}
