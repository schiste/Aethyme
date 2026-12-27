//! Committing and rotating a session.

use super::*;

impl<'db> IndexSession<'db> {
    /// Insert (or overwrite) a node row in the given primary table.
    ///
    /// Caller picks the table; higher-level helpers such as `insert_file`,
    /// `insert_area`, and `insert_function` layer path/symbol secondary-index
    /// writes on top of this primitive.
    pub fn insert_node(
        &mut self,
        table: TableDefinition<&str, &[u8]>,
        key: &str,
        value: &impl Serialize,
    ) -> Result<(), GraphStoreError> {
        let bytes = bincode::serialize(value)?;
        let written = bytes.len();
        {
            let txn = self
                .txn
                .as_ref()
                .expect("IndexSession invariant: txn present");
            let mut t = txn.open_table(table)?;
            t.insert(key, bytes.as_slice())?;
        }
        self.ops_since_rotate += 1;
        self.bytes_since_rotate += written;
        if self.should_rotate() {
            self.rotate()?;
        }
        Ok(())
    }

    /// Insert one logical edge as two adjacency rows: `(src → kind/dst)` in
    /// EDGES_OUT and `(dst → kind/src)` in EDGES_IN. Counted as one op.
    pub fn insert_edge(
        &mut self,
        src: &str,
        dst: &str,
        kind: EdgeKind,
        confidence: u16,
        source: InternedStr,
    ) -> Result<(), GraphStoreError> {
        let out_record = AdjacencyRecord {
            kind: kind.clone(),
            other: InternedStr::from(dst),
            confidence,
            source: source.clone(),
        };
        let in_record = AdjacencyRecord {
            kind,
            other: InternedStr::from(src),
            confidence,
            source,
        };
        let kind_key = edge_kind_label(&out_record.kind);
        let edge_record = Edge::new(
            src,
            dst,
            out_record.kind.clone(),
            confidence,
            out_record.source.clone(),
        );
        let out_bytes = bincode::serialize(&out_record)?;
        let in_bytes = bincode::serialize(&in_record)?;
        let edge_bytes = bincode::serialize(&edge_record)?;
        let written = out_bytes.len() + in_bytes.len() + edge_bytes.len();
        {
            let txn = self
                .txn
                .as_ref()
                .expect("IndexSession invariant: txn present");
            let mut out = txn.open_multimap_table(EDGES_OUT)?;
            out.insert(src, out_bytes.as_slice())?;
            let mut inv = txn.open_multimap_table(EDGES_IN)?;
            inv.insert(dst, in_bytes.as_slice())?;
            let mut by_kind = txn.open_multimap_table(EDGES_BY_KIND)?;
            by_kind.insert(kind_key, edge_bytes.as_slice())?;
        }
        self.ops_since_rotate += 1;
        self.bytes_since_rotate += written;
        if self.should_rotate() {
            self.rotate()?;
        }
        Ok(())
    }

    /// Append `node_id` under `path` in a multimap path index
    /// (FUNCTIONS_BY_PATH or NODES_BY_PATH). No counter increment — these
    /// are tiny side effects of a parent insert.
    pub fn add_path_index(
        &mut self,
        table: MultimapTableDefinition<&str, &str>,
        path: &str,
        node_id: &str,
    ) -> Result<(), GraphStoreError> {
        let txn = self
            .txn
            .as_ref()
            .expect("IndexSession invariant: txn present");
        let mut t = txn.open_multimap_table(table)?;
        t.insert(path, node_id)?;
        Ok(())
    }

    /// Append a bincoded risk record under `scope` in RISK_FLAGS.
    pub fn add_risk(&mut self, scope: &str, value: &impl Serialize) -> Result<(), GraphStoreError> {
        let bytes = bincode::serialize(value)?;
        let written = bytes.len();
        {
            let txn = self
                .txn
                .as_ref()
                .expect("IndexSession invariant: txn present");
            let mut t = txn.open_multimap_table(RISK_FLAGS)?;
            t.insert(scope, bytes.as_slice())?;
        }
        self.ops_since_rotate += 1;
        self.bytes_since_rotate += written;
        if self.should_rotate() {
            self.rotate()?;
        }
        Ok(())
    }
}
