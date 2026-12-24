use super::*;

impl Entry {
    pub(super) fn domain(&self) -> Result<&str> {
        if self.node.kind == Kind::Domain {
            Ok(&self.node.id)
        } else {
            self.node
                .home
                .as_deref()
                .ok_or_else(|| "missing home".into())
        }
    }

    fn validate(&self) -> Result<()> {
        let n = &self.node;
        if !domains::valid_id(n.kind, &n.id)
            || n.layer != Layer::Intent
            || self.governance.is_some() != (n.kind == Kind::Domain)
            || (n.kind == Kind::Domain && n.home.is_some())
            || self.links.iter().any(|e| e.from != n.id)
        {
            return Err("invalid authored entry".into());
        }
        match (&self.resource, &n.profile) {
            (Some(r), Some(p)) if r.id == n.id && p.id == r.id && p.revision == r.revision => {
                r.validate().map_err(String::from)
            }
            (None, None) => Ok(()),
            _ => Err("profile identity or revision mismatch".into()),
        }
    }
}

impl Snapshot {
    pub fn validate(&self) -> Result<Graph> {
        let mut forest = domains::Forest::new();
        let mut nodes = Vec::new();
        let mut edges = Vec::new();
        for (id, entry) in &self.entries {
            if id != &entry.node.id {
                return Err("entry key diverged from stable identity".into());
            }
            entry.validate()?;
            if let Some(policy) = &entry.governance {
                forest.insert(entry.node.id.clone(), policy.clone());
            }
            nodes.push(entry.node.clone());
            edges.extend(entry.links.iter().cloned());
        }
        for entry in self.entries.values() {
            domains::resolve(&forest, entry.domain()?).map_err(|_| "invalid domain chain")?;
        }
        Graph::rebuild(nodes, edges).map_err(|_| "repair invalid links before publication".into())
    }

    pub(super) fn shards(&mut self) -> Result<BTreeMap<String, Vec<u8>>> {
        let mut grouped = BTreeMap::<String, Vec<u8>>::new();
        let mut budget = 128 * 1024 * 1024usize;
        for entry in self.entries.values() {
            let shard = grouped.entry(entry.domain()?.into()).or_default();
            let row = codec::line(entry)?;
            budget = budget
                .checked_sub(row.len())
                .ok_or("knowledge snapshot exceeds read budget of 128 MiB")?;
            shard.extend(row);
            if shard.len() > 32 * 1024 * 1024 {
                return Err("domain exceeds shard limit of 32 MiB".into());
            }
        }
        let mut changed = BTreeMap::new();
        for (domain, bytes) in grouped {
            let hash = codec::digest(&bytes);
            if self.manifest.shards.get(&domain) != Some(&hash) {
                self.manifest.shards.insert(domain, hash.clone());
                changed.insert(hash, bytes);
            }
        }
        Ok(changed)
    }
}
