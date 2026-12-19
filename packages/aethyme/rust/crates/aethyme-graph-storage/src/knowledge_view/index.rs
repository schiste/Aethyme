use super::*;

impl Index {
    pub(super) fn add(
        &mut self,
        id: &str,
        e: &Entry,
        forest: &Forest,
        clearance: Visibility,
    ) -> Result<usize, Error> {
        if e.node.id != id {
            return Err(Error::Identity);
        }
        let home = if e.governance.is_some() {
            Some(id)
        } else {
            e.node.home.as_deref()
        };
        let Some(domain) = home else {
            return Err(Error::UnresolvedPolicy);
        };
        let (policy, _) = domains::resolve(forest, domain).map_err(|_| Error::UnresolvedPolicy)?;
        if policy.visibility > clearance
            || !policy.denied.is_empty()
            || e.resource
                .as_ref()
                .is_some_and(|r| !r.visible(policy.visibility, clearance))
        {
            return Ok(0);
        }
        self.visible.insert(id.to_string());
        let keys = keys(e, domain);
        let count = keys.len();
        for key in keys {
            self.hits.entry(key).or_default().insert(id.to_string());
        }
        Ok(count)
    }
}

fn keys(e: &Entry, domain: &str) -> BTreeSet<Posting> {
    let mut keys = BTreeSet::from([Posting::Domain(domain.into())]);
    if let Some(range) = &e.node.source {
        keys.insert(Posting::Path(range.path.clone()));
    }
    for edge in &e.links {
        keys.insert(Posting::Incoming(edge.relation, edge.to.clone()));
    }
    if let Some(t) = &e.terms {
        for label in t.preferred.values().chain(&t.aliases).chain(&t.historical) {
            keys.insert(Posting::Alias(label.to_lowercase()));
        }
    }
    if let Some(r) = &e.resource {
        for edition in &r.editions {
            for word in edition
                .title
                .split_whitespace()
                .chain(edition.body.split_whitespace())
            {
                keys.insert(Posting::Term(word.to_lowercase()));
            }
        }
    }
    keys
}
