use super::*;

impl Review {
    pub(super) fn check_combined(&mut self, base: &Snapshot) {
        let mut successors = BTreeMap::new();
        for (id, entry) in &self.candidate {
            if let Some(old) = base.entries.get(id) {
                if old.node.kind != entry.node.kind || old.node.layer != entry.node.layer {
                    self.conflicts.insert(format!("{id}.identity"));
                }
                if old.governance != entry.governance
                    || old.node.home != entry.node.home
                    || old
                        .resource
                        .as_ref()
                        .map(|r| (&r.lifecycle.visibility, &r.lifecycle.authority))
                        != entry
                            .resource
                            .as_ref()
                            .map(|r| (&r.lifecycle.visibility, &r.lifecycle.authority))
                {
                    self.conflicts.insert(format!("{id}.policy-review"));
                }
            }
            for edge in &entry.links {
                if !self.candidate.contains_key(&edge.to) {
                    self.conflicts
                        .insert(format!("{id}.remove-versus-use.{}", edge.to));
                }
                if edge.relation == Relation::Supersedes
                    && successors
                        .insert(&edge.to, id)
                        .is_some_and(|prior| prior != id)
                {
                    self.conflicts.insert(format!("{}.supersession", edge.to));
                }
            }
        }
        let combined = Snapshot {
            entries: std::mem::take(&mut self.candidate),
            ..Default::default()
        };
        if let Err(reason) = combined.validate() {
            self.conflicts.insert(format!("candidate.{reason}"));
        }
        self.candidate = combined.entries;
    }
}
