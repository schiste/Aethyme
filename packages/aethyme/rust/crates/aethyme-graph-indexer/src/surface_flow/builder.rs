//! Adding surface nodes and their edges.

use super::*;

impl<'a> SurfaceBuilder<'a> {
    pub(in crate::surface_flow) fn new(ctx: &'a IndexerContext, indexed: &'a IndexedFile) -> Self {
        Self {
            ctx,
            indexed,
            file_id: indexed.top_node.id().clone(),
            nodes: Vec::new(),
            edges: Vec::new(),
            seen_nodes: BTreeSet::new(),
            seen_edges: BTreeSet::new(),
        }
    }

    pub(in crate::surface_flow) fn push(
        &mut self,
        kind: NodeKind,
        edge_attrs: EdgeAttributes,
        raw_name: &str,
        detail: &str,
        line: u32,
        metadata: &[(&str, String)],
    ) -> Result<(), LanguageIndexError> {
        self.push_with_edges(kind, &[edge_attrs], raw_name, detail, line, metadata)
    }

    pub(in crate::surface_flow) fn push_with_edges(
        &mut self,
        kind: NodeKind,
        edge_attrs: &[EdgeAttributes],
        raw_name: &str,
        detail: &str,
        line: u32,
        metadata: &[(&str, String)],
    ) -> Result<(), LanguageIndexError> {
        let name = compact_name(raw_name);
        if name.is_empty() {
            return Ok(());
        }
        let range = SourceRange::new(line.max(1), line.max(1)).map_err(|e| {
            LanguageIndexError::NodeConstruction {
                message: e.to_string(),
            }
        })?;
        let metadata = metadata
            .iter()
            .map(|(key, value)| ((*key).into(), value.as_str().into()))
            .collect::<BTreeMap<Box<str>, Box<str>>>();
        let surface = SurfaceFlowNode::new(
            kind,
            self.ctx.repo_name(),
            &self.indexed.source_path,
            &name,
            detail,
            range,
            metadata,
        )
        .map_err(|e| LanguageIndexError::NodeConstruction {
            message: e.to_string(),
        })?;
        let id = surface.id().clone();
        if self.seen_nodes.insert(id.as_str().to_string()) {
            self.nodes.push(node_for_kind(kind, surface));
        }
        for attrs in edge_attrs {
            self.push_file_edge(id.clone(), attrs.clone());
        }
        Ok(())
    }

    fn push_file_edge(&mut self, to: NodeId, attrs: EdgeAttributes) {
        let edge_kind = attrs.kind();
        let key = (
            self.file_id.as_str().to_string(),
            to.as_str().to_string(),
            edge_kind,
        );
        if !self.seen_edges.insert(key) {
            return;
        }
        self.edges.push(Edge::new(
            self.file_id.clone(),
            to,
            attrs,
            Source::Derived,
            Confidence::from_milli(850).expect("surface-flow confidence is in range"),
        ));
    }
}
