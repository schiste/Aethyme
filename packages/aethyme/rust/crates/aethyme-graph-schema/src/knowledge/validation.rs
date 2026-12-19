use super::{Graph, Kind, Relation, VERSION};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Default, serde::Serialize)]
pub struct Audit {
    pub action: Option<&'static str>,
    pub samples: usize,
    pub unsupported: usize,
    pub dangling: usize,
    pub invalid: usize,
    pub cyclic: BTreeSet<Relation>,
    pub unresolved: BTreeMap<Kind, usize>,
    pub duration_us: u128,
}

impl Graph {
    pub fn audit(&self) -> Audit {
        let start = std::time::Instant::now();
        let mut a = Audit {
            samples: self.nodes.len() + self.edges.len(),
            ..Audit::default()
        };
        if self.schema_version != VERSION {
            a.unsupported = 1;
            a.action = Some("upgrade_client_and_rebuild_from_sources");
        } else {
            self.validate(&mut a);
            if a.invalid + a.dangling > 0 || !a.cyclic.is_empty() {
                a.action = Some("repair_sources_and_rebuild");
            }
        }
        a.duration_us = start.elapsed().as_micros();
        a
    }

    fn validate(&self, a: &mut Audit) {
        let mut ids = BTreeMap::new();
        for n in &self.nodes {
            if n.partial {
                *a.unresolved.entry(n.kind).or_default() += 1;
            }
            if n.id.trim().is_empty()
                || ids.insert(&n.id, n.kind).is_some()
                || n.source.as_ref().is_some_and(|s| {
                    s.path.is_empty()
                        || s.revision.is_empty()
                        || s.start_line == 0
                        || s.end_line < s.start_line
                })
                || n.profile
                    .as_ref()
                    .is_some_and(|p| p.id.is_empty() || p.revision.is_empty())
            {
                a.invalid += 1;
            }
        }
        for n in &self.nodes {
            if n.home
                .as_ref()
                .is_some_and(|id| ids.get(id) != Some(&Kind::Domain))
            {
                a.dangling += 1;
            }
        }
        let mut parents = BTreeSet::new();
        let mut edges = BTreeSet::new();
        for e in &self.edges {
            a.dangling +=
                usize::from(!ids.contains_key(&e.from)) + usize::from(!ids.contains_key(&e.to));
            if !edges.insert(e) || e.relation == Relation::Contains && !parents.insert(&e.to) {
                a.invalid += 1;
            }
        }
        for relation in [
            Relation::Contains,
            Relation::Supersedes,
            Relation::DerivedFrom,
            Relation::Broader,
        ] {
            if self.cyclic(relation) {
                a.cyclic.insert(relation);
            }
        }
    }

    fn cyclic(&self, relation: Relation) -> bool {
        let mut degree = BTreeMap::new();
        let mut next = BTreeMap::new();
        for edge in self.edges.iter().filter(|e| e.relation == relation) {
            degree.entry(&edge.from).or_insert(0usize);
            *degree.entry(&edge.to).or_default() += 1;
            next.entry(&edge.from)
                .or_insert_with(Vec::new)
                .push(&edge.to);
        }
        let mut ready: Vec<_> = degree
            .iter()
            .filter_map(|(&k, &n)| (n == 0).then_some(k))
            .collect();
        let mut remaining = degree.len();
        while let Some(node) = ready.pop() {
            remaining -= 1;
            for child in next.get(node).into_iter().flatten() {
                if let Some(n) = degree.get_mut(child) {
                    *n -= 1;
                    if *n == 0 {
                        ready.push(*child);
                    }
                }
            }
        }
        remaining != 0
    }
}
