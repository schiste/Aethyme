use super::*;

impl View {
    /// Replace both delta sets in one publication. A missing key falls through,
    /// while an explicit None masks the entry in both earlier layers.
    pub fn refresh(
        &mut self,
        key: &Key,
        session: &str,
        staged: &Changes,
        working: &Changes,
        cancel: &AtomicBool,
    ) -> Result<Cost, Error> {
        let started = std::time::Instant::now();
        if key != &self.base.key || session != self.session {
            return Err(Error::Identity);
        }
        let mut cost = Cost::default();
        let mut build = |changes: &Changes| -> Result<Delta, Error> {
            let mut delta = Delta::default();
            for (id, entry) in changes {
                if cancel.load(Ordering::Relaxed) {
                    return Err(Error::Cancelled);
                }
                if self.base.forest.contains_key(id)
                    || entry.as_ref().is_some_and(|e| e.governance.is_some())
                {
                    // A parent policy change may invalidate every descendant.
                    return Err(Error::RebuildRequired);
                }
                cost.examined += 1;
                delta.shadowed.insert(id.clone());
                if let Some(e) = entry {
                    cost.postings += delta.index.add(id, e, &self.base.forest, key.clearance)?;
                }
            }
            Ok(delta)
        };
        let staged = build(staged)?;
        let working = build(working)?;
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        self.staged = staged;
        self.working = working;
        cost.elapsed_us = started.elapsed().as_micros();
        Ok(cost)
    }

    fn visible(&self, id: &str) -> bool {
        for delta in [&self.working, &self.staged] {
            if delta.shadowed.contains(id) {
                return delta.index.visible.contains(id);
            }
        }
        self.base.index.visible.contains(id)
    }

    /// The caller supplies the current generation key to reject stale views
    /// after a policy change or rebase. No peer layer participates.
    pub fn lookup(
        &self,
        key: &Key,
        session: &str,
        posting: &Posting,
        limit: usize,
    ) -> Result<Vec<String>, Error> {
        if key != &self.base.key || session != self.session {
            return Err(Error::Identity);
        }
        if let Posting::Incoming(_, target) = posting
            && !self.visible(target)
        {
            return Ok(Vec::new());
        }
        let mut found = BTreeSet::new();
        let limit = limit.min(1000);
        if limit == 0 {
            return Ok(Vec::new());
        }
        for (level, index) in [&self.working.index, &self.staged.index, &self.base.index]
            .into_iter()
            .enumerate()
        {
            let Some(ids) = index.hits.get(posting) else {
                continue;
            };
            for id in ids {
                if level > 0 && self.working.shadowed.contains(id)
                    || level > 1 && self.staged.shadowed.contains(id)
                {
                    continue;
                }
                if found.len() == limit && found.last().is_some_and(|last| last <= id) {
                    break;
                }
                found.insert(id.clone());
                if found.len() > limit {
                    found.pop_last();
                }
            }
        }
        Ok(found.into_iter().collect())
    }
}
