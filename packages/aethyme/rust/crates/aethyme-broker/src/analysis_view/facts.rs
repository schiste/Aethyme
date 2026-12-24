//! Reading the facts of a view.

use super::*;

impl ViewReader {
    pub fn manifest(&self) -> &ViewManifest {
        &self.manifest
    }

    pub(super) fn facts(&self) -> Result<Facts, ViewError> {
        let corrupt = |detail: String| ViewError::Corrupt {
            view: self.manifest.view.clone(),
            detail,
        };
        let store = FragmentStore::open(self.dir.join("facts"))
            .map_err(|error| corrupt(error.to_string()))?;
        let mut facts = Facts {
            file_of: BTreeMap::new(),
            name_of: BTreeMap::new(),
            incoming: BTreeMap::new(),
            by_file: BTreeMap::new(),
        };
        for path in store
            .list_indexed_source_paths()
            .map_err(|error| corrupt(error.to_string()))?
        {
            let fragment = store
                .read_fragment(&path)
                .map_err(|error| corrupt(error.to_string()))?;
            for node in fragment.nodes() {
                facts.file_of.insert(node.id().clone(), path.clone());
                facts.name_of.insert(
                    node.id().clone(),
                    (node.kind(), node.name().map(str::to_string)),
                );
                facts
                    .by_file
                    .entry(path.clone())
                    .or_default()
                    .push(node.id().clone());
            }
            for edge in fragment.edges() {
                if QUERY_EDGES.contains(&edge.kind()) {
                    facts
                        .incoming
                        .entry(edge.dst_id().clone())
                        .or_default()
                        .push((edge.src_id().clone(), edge.kind()));
                }
            }
        }
        for sources in facts.incoming.values_mut() {
            sources.sort();
            sources.dedup();
        }
        Ok(facts)
    }
}
