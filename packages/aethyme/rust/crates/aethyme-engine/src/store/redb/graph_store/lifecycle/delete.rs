//! Creating and verifying the schema.

use super::*;

impl GraphStore {
    /// Remove the file row at `file_id` and every adjacency row touching it.
    ///
    /// Mirrors the SurrealDB writer's `delete_file_data` scope: file row +
    /// edges. Does not touch areas, risks, or symbol-level tables (functions
    /// and classes aren't persisted today). Used for incremental re-indexing.
    ///
    /// Two-pass: first read out the partner sets, then delete from both
    /// adjacency tables. Reading and writing in the same write transaction is
    /// fine — redb's read-your-own-writes within a txn covers it.
    pub fn delete_file_data(&self, file_id: &str) -> Result<(), GraphStoreError> {
        let txn = self.db.begin_write()?;
        {
            // Collect partners before mutating, since we'll delete from both
            // EDGES_OUT (keyed by src) and EDGES_IN (keyed by dst).
            let outgoing_partners: Vec<(Vec<u8>, InternedStr)> = {
                let out = txn.open_multimap_table(EDGES_OUT)?;
                out.get(file_id)?
                    .map(|r| {
                        let v = r?.value().to_vec();
                        let rec: AdjacencyRecord = bincode::deserialize(&v)?;
                        Ok::<_, GraphStoreError>((v, rec.other))
                    })
                    .collect::<Result<Vec<_>, _>>()?
            };
            let incoming_partners: Vec<(Vec<u8>, InternedStr)> = {
                let inv = txn.open_multimap_table(EDGES_IN)?;
                inv.get(file_id)?
                    .map(|r| {
                        let v = r?.value().to_vec();
                        let rec: AdjacencyRecord = bincode::deserialize(&v)?;
                        Ok::<_, GraphStoreError>((v, rec.other))
                    })
                    .collect::<Result<Vec<_>, _>>()?
            };

            // Delete edges from EDGES_OUT[file_id] and the matching rows in
            // EDGES_IN[partner].
            {
                let mut out = txn.open_multimap_table(EDGES_OUT)?;
                out.remove_all(file_id)?;
            }
            {
                let mut inv = txn.open_multimap_table(EDGES_IN)?;
                for (out_bytes, partner) in &outgoing_partners {
                    // Reconstruct the matching EDGES_IN row: same kind, same
                    // confidence, same source, but `other` flipped to file_id.
                    let out_rec: AdjacencyRecord = bincode::deserialize(out_bytes)?;
                    let in_rec = AdjacencyRecord {
                        kind: out_rec.kind,
                        other: InternedStr::from(file_id),
                        confidence: out_rec.confidence,
                        source: out_rec.source,
                    };
                    let in_bytes = bincode::serialize(&in_rec)?;
                    inv.remove(partner.as_str(), in_bytes.as_slice())?;
                }
            }

            // Symmetric: delete EDGES_IN[file_id] and the matching rows in
            // EDGES_OUT[partner].
            {
                let mut inv = txn.open_multimap_table(EDGES_IN)?;
                inv.remove_all(file_id)?;
            }
            {
                let mut out = txn.open_multimap_table(EDGES_OUT)?;
                for (in_bytes, partner) in &incoming_partners {
                    let in_rec: AdjacencyRecord = bincode::deserialize(in_bytes)?;
                    let out_rec = AdjacencyRecord {
                        kind: in_rec.kind,
                        other: InternedStr::from(file_id),
                        confidence: in_rec.confidence,
                        source: in_rec.source,
                    };
                    let out_bytes = bincode::serialize(&out_rec)?;
                    out.remove(partner.as_str(), out_bytes.as_slice())?;
                }
            }
            {
                let mut by_kind = txn.open_multimap_table(EDGES_BY_KIND)?;
                for (out_bytes, partner) in &outgoing_partners {
                    let out_rec: AdjacencyRecord = bincode::deserialize(out_bytes)?;
                    let edge = Edge::new(
                        file_id,
                        partner.as_str(),
                        out_rec.kind.clone(),
                        out_rec.confidence,
                        out_rec.source,
                    );
                    let edge_bytes = bincode::serialize(&edge)?;
                    by_kind.remove(edge_kind_label(&out_rec.kind), edge_bytes.as_slice())?;
                }
                for (in_bytes, partner) in &incoming_partners {
                    let in_rec: AdjacencyRecord = bincode::deserialize(in_bytes)?;
                    let edge = Edge::new(
                        partner.as_str(),
                        file_id,
                        in_rec.kind.clone(),
                        in_rec.confidence,
                        in_rec.source,
                    );
                    let edge_bytes = bincode::serialize(&edge)?;
                    by_kind.remove(edge_kind_label(&in_rec.kind), edge_bytes.as_slice())?;
                }
            }

            // The file row itself.
            let mut files = txn.open_table(FILES)?;
            files.remove(file_id)?;
        }
        txn.commit()?;
        Ok(())
    }
}
