//! In-process read generations. Persistence belongs to the qualified store.
//! Input changes must already have passed the knowledge transaction validator.
use crate::knowledge::{Entry, Snapshot};
use aethyme_graph_schema::knowledge::{
    Relation, Visibility,
    domains::{self, Forest},
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

mod index;
pub mod pool;
#[cfg(test)]
mod tests;
mod view;

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct Key {
    pub repository: String,
    pub committed_revision: String,
    pub clearance: Visibility,
    pub policy_revision: String,
    pub analyzer: String,
    pub schema: u32,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Posting {
    Path(String),
    Domain(String),
    Alias(String),
    Term(String),
    Incoming(Relation, String),
}

#[derive(Default)]
struct Index {
    visible: BTreeSet<String>,
    hits: BTreeMap<Posting, BTreeSet<String>>,
}

pub struct Generation {
    key: Key,
    forest: Forest,
    index: Index,
}

#[derive(Default)]
struct Delta {
    shadowed: BTreeSet<String>,
    index: Index,
}

pub type Changes = BTreeMap<String, Option<Entry>>;

pub struct View {
    base: Arc<Generation>,
    session: String,
    staged: Delta,
    working: Delta,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Error {
    Identity,
    RebuildRequired,
    Cancelled,
    UnresolvedPolicy,
}

#[derive(Debug, Default)]
pub struct Cost {
    pub examined: usize,
    pub postings: usize,
    pub elapsed_us: u128,
}

impl Generation {
    pub fn build(
        key: Key,
        source: &Snapshot,
        cancel: &AtomicBool,
    ) -> Result<(Arc<Self>, Cost), Error> {
        let started = std::time::Instant::now();
        if key.schema != aethyme_graph_schema::knowledge::VERSION
            || key.committed_revision != source.revision
            || [
                &key.committed_revision,
                &key.repository,
                &key.policy_revision,
                &key.analyzer,
            ]
            .iter()
            .any(|s| s.trim().is_empty())
        {
            return Err(Error::Identity);
        }
        let forest = source
            .entries
            .iter()
            .filter_map(|(id, e)| e.governance.clone().map(|d| (id.clone(), d)))
            .collect();
        let mut generation = Self {
            key,
            forest,
            index: Index::default(),
        };
        let mut cost = Cost::default();
        for (id, entry) in &source.entries {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            cost.examined += 1;
            cost.postings +=
                generation
                    .index
                    .add(id, entry, &generation.forest, generation.key.clearance)?;
        }
        cost.elapsed_us = started.elapsed().as_micros();
        Ok((Arc::new(generation), cost))
    }

    pub fn session(self: &Arc<Self>, key: &Key, session: &str) -> Result<View, Error> {
        if key != &self.key || session.trim().is_empty() {
            return Err(Error::Identity);
        }
        Ok(View {
            base: Arc::clone(self),
            session: session.into(),
            staged: Delta::default(),
            working: Delta::default(),
        })
    }
}
