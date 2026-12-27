//! Observing one file's coverage.

use super::*;

pub(crate) fn observe_file(
    indexed: &IndexedFile,
    built: &BuiltFragment,
    content: Option<&str>,
    parser: Option<&str>,
    status: CoverageFileStatus,
    exclusion_reason: Option<ExclusionReason>,
) -> FileCoverageObservation {
    let byte_size = match &indexed.top_node {
        Node::File(file) => file.byte_size(),
        Node::NonCodeFile(_) => 0,
        _ => 0,
    };
    let mut units = Vec::new();
    let mut unlocated_units = 0;
    if let Some(content) = content
        && let Some(unit_status) = unit_status(status)
        && matches!(&indexed.top_node, Node::File(_))
    {
        units.push(GraphUnit {
            path: indexed.source_path.to_string(),
            symbol_identity: None,
            kind: NodeKind::File.name().into(),
            language: indexed.language.to_string(),
            parser: parser.map(str::to_owned),
            start: UnitPosition {
                line: 1,
                byte_offset: 0,
            },
            end: UnitPosition {
                line: line_count(content),
                byte_offset: content.len() as u64,
            },
            content_digest: digest(content.as_bytes()),
            graph_node_ref: indexed.top_node.id().as_str().to_string(),
            coverage_status: unit_status,
        });
    }

    for node in built
        .fragment
        .nodes()
        .iter()
        .filter(|node| is_code_unit_kind(node.kind()))
    {
        let Some(content) = content else {
            continue;
        };
        let Some(range) = node.source_range() else {
            unlocated_units += 1;
            continue;
        };
        let Some((start, end)) = range_offsets(content, range) else {
            unlocated_units += 1;
            continue;
        };
        let Some(unit_status) = unit_status(status) else {
            continue;
        };
        let symbol_identity = node
            .name()
            .map(str::to_owned)
            .or_else(|| Some(format!("{}@{}", node.kind().name(), start,)));
        units.push(GraphUnit {
            path: indexed.source_path.to_string(),
            symbol_identity,
            kind: node.kind().name().into(),
            language: indexed.language.to_string(),
            parser: parser.map(str::to_owned),
            start: UnitPosition {
                line: range.start_line(),
                byte_offset: start as u64,
            },
            end: UnitPosition {
                line: range.end_line(),
                byte_offset: end as u64,
            },
            content_digest: digest(&content.as_bytes()[start..end]),
            graph_node_ref: node.id().as_str().to_string(),
            coverage_status: unit_status,
        });
    }

    sort_units(&mut units);
    FileCoverageObservation {
        path: indexed.source_path.to_string(),
        language: indexed.language.to_string(),
        parser: parser.map(str::to_owned),
        status,
        byte_size,
        source_bytes_read: content.map_or(0, |content| content.len()) as u64,
        exclusion_reason,
        unlocated_units,
        units,
    }
}

// Reuse the current pass's fragments and language observations. No source
// rereads, parser calls, or graph-store queries are needed for this projection.
pub(in crate::coverage) fn use_evidence(
    observations: &[FileCoverageObservation],
    fragments: &[BuiltFragment],
) -> BTreeMap<String, GraphUseEvidence> {
    let languages: BTreeMap<&str, &str> = observations
        .iter()
        .map(|observation| (observation.path.as_str(), observation.language.as_str()))
        .collect();
    let mut evidence: BTreeMap<String, GraphUseEvidence> = BTreeMap::new();
    for observation in observations {
        evidence
            .entry(observation.language.clone())
            .or_default()
            .files += 1;
    }
    let mut nodes = BTreeMap::new();
    for fragment in fragments {
        let language = languages
            .get(fragment.source_path.as_ref())
            .copied()
            .unwrap_or("unknown");
        for node in fragment.fragment.nodes() {
            nodes.insert(node.id().as_str(), (language, node.kind()));
            if is_code_unit_kind(node.kind()) {
                evidence.entry(language.to_owned()).or_default().symbols += 1;
            }
        }
    }
    for fragment in fragments {
        for edge in fragment.fragment.edges() {
            // Impact follows outgoing code relationships. Test/document links
            // describe their subject, so attribute them to the destination.
            let endpoint = match edge.kind() {
                EdgeKind::Imports | EdgeKind::Calls => edge.src_id(),
                EdgeKind::Tests | EdgeKind::Documents => edge.dst_id(),
                _ => continue,
            };
            let language = nodes
                .get(endpoint.as_str())
                .map_or("unknown", |(language, _)| *language);
            let bucket = evidence.entry(language.to_owned()).or_default();
            let resolved = nodes
                .get(edge.dst_id().as_str())
                .is_some_and(|(_, kind)| *kind != NodeKind::UnresolvedSymbol);
            match edge.kind() {
                EdgeKind::Imports if resolved => bucket.imports += 1,
                EdgeKind::Imports => bucket.unresolved_imports += 1,
                EdgeKind::Calls if resolved => bucket.calls += 1,
                EdgeKind::Calls => bucket.unresolved_calls += 1,
                EdgeKind::Tests => bucket.tests += 1,
                EdgeKind::Documents => bucket.documents += 1,
                _ => unreachable!("only selected use relationships are projected"),
            }
        }
    }
    evidence
}

pub(in crate::coverage) fn observe_file_counts(
    report: &mut GraphCoverage,
    observation: &FileCoverageObservation,
    repo_root: &std::path::Path,
) {
    let byte_size = if observation.status == CoverageFileStatus::NonCode {
        std::fs::metadata(repo_root.join(&observation.path))
            .map(|metadata| metadata.len())
            .unwrap_or(observation.byte_size)
    } else {
        observation.byte_size
    };
    report.files.eligible += 1;
    report.bytes.discovered += byte_size;
    report.bytes.eligible += byte_size;
    report.bytes.source_read += observation.source_bytes_read;
    match observation.status {
        CoverageFileStatus::Parsed => {
            report.files.parsed += 1;
            report.bytes.parsed += byte_size;
        }
        CoverageFileStatus::Partial => {
            report.files.partial += 1;
            report.bytes.partial += byte_size;
        }
        CoverageFileStatus::Unsupported => {
            report.files.unsupported += 1;
            report.bytes.unsupported += byte_size;
        }
        CoverageFileStatus::NonCode => {
            report.files.non_code += 1;
            report.bytes.non_code += byte_size;
        }
    }
    let language = report
        .by_language
        .entry(observation.language.clone())
        .or_default();
    language.observe(observation.status, byte_size);
    let parser_key = match observation.status {
        CoverageFileStatus::NonCode => "none".to_string(),
        CoverageFileStatus::Unsupported => "unavailable".to_string(),
        CoverageFileStatus::Parsed | CoverageFileStatus::Partial => observation
            .parser
            .clone()
            .unwrap_or_else(|| "unavailable".into()),
    };
    report
        .by_parser
        .entry(parser_key)
        .or_default()
        .observe(observation.status, byte_size);
    if let Some(reason) = observation.exclusion_reason {
        *report.exclusion_reasons.entry(reason).or_default() += 1;
    }
}

pub(in crate::coverage) fn increment(map: &mut BTreeMap<String, u64>, key: &str) {
    *map.entry(key.to_string()).or_default() += 1;
}
