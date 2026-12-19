use super::*;

impl Review {
    fn field<T: Clone + PartialEq>(
        &mut self,
        id: &str,
        name: &str,
        old: &T,
        left: &T,
        right: &T,
    ) -> T {
        if right == old || right == left {
            return left.clone();
        }
        let path = format!("{id}.{name}");
        if left == old {
            self.independent += 1;
            self.changes.insert(path);
            right.clone()
        } else {
            self.conflicts.insert(path);
            left.clone()
        }
    }

    pub(super) fn combine(&mut self, old: &Entry, left: &Entry, right: &Entry) -> Result<Entry> {
        let id = &old.node.id;
        let mut next = left.clone();
        macro_rules! field{
            ($($name:ident).+)=>{self.field(id,stringify!($($name).+),&old.$($name).+,&left.$($name).+,&right.$($name).+)};
        }
        next.node.home = field!(node.home);
        next.node.source = field!(node.source);
        next.node.partial = field!(node.partial);
        next.governance = field!(governance);
        next.terms = field!(terms);
        // A qualifier change is not an unrelated addition alongside another
        // change to the same edge, including removal.
        let mut variants = BTreeMap::new();
        for (side, entry) in [old, left, right].into_iter().enumerate() {
            for edge in &entry.links {
                let map = variants
                    .entry((edge.relation, &edge.to))
                    .or_insert_with(|| [BTreeSet::new(), BTreeSet::new(), BTreeSet::new()]);
                map[side].insert(&edge.qualifier);
            }
        }
        for ((kind, target), [base, ours, theirs]) in variants {
            if ours != base && theirs != base && ours != theirs {
                self.conflicts
                    .insert(format!("{id}.qualifier.{kind:?}.{target}"));
            }
        }
        next.links.clear();
        let edges: BTreeSet<_> = old
            .links
            .iter()
            .chain(&left.links)
            .chain(&right.links)
            .collect();
        for edge in edges {
            let key = format!("links.{:?}.{}", edge.relation, edge.to);
            if self.field(
                id,
                &key,
                &old.links.contains(edge),
                &left.links.contains(edge),
                &right.links.contains(edge),
            ) {
                next.links.insert(edge.clone());
            }
        }
        if let (Some(b), Some(l), Some(r)) = (&old.resource, &left.resource, &right.resource)
            && l != b
            && r != b
            && l != r
        {
            let mut merged = l.clone();
            macro_rules! part{
                ($($name:ident).+)=>{self.field(id,stringify!($($name).+),&b.$($name).+,&l.$($name).+,&r.$($name).+)};
            }
            merged.editions = part!(editions);
            merged.profiles = part!(profiles);
            merged.evidence = part!(evidence);
            merged.lifecycle.editorial = part!(lifecycle.editorial);
            merged.lifecycle.applicability = part!(lifecycle.applicability);
            merged.lifecycle.implementation = part!(lifecycle.implementation);
            merged.lifecycle.authority = part!(lifecycle.authority);
            merged.lifecycle.visibility = part!(lifecycle.visibility);
            merged.provenance.source = part!(provenance.source);
            merged.provenance.source_revision = part!(provenance.source_revision);
            merged.provenance.actor = part!(provenance.actor);
            merged.provenance.rationale = part!(provenance.rationale);
            merged.provenance.rejected_alternatives = part!(provenance.rejected_alternatives);
            // Never reuse checks issued for either individual version.
            merged.revision.clear();
            merged.revision = codec::digest(&codec::line(&merged)?);
            next.node.profile = Some(ProfileRef {
                id: id.clone(),
                revision: merged.revision.clone(),
            });
            next.resource = Some(merged);
        } else {
            next.resource = field!(resource);
            next.node.profile = field!(node.profile);
        }
        Ok(next)
    }
}
