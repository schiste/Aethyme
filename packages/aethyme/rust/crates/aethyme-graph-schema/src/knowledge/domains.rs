//! Policy and terminology are keyed by identity, independent of file placement.
use super::Visibility;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub visibility: Visibility,
    pub denied: BTreeSet<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Domain {
    pub parent: Option<String>,
    pub policy: Policy,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Terms {
    pub preferred: BTreeMap<String, String>,
    pub aliases: BTreeSet<String>,
    pub historical: BTreeSet<String>,
    pub external: BTreeSet<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Missing,
    Cycle,
    Collision,
    Invalid,
    Entropy,
}

pub type Forest = BTreeMap<String, Domain>;

/// Returns the effective restrictions and number of domains examined.
pub fn resolve(forest: &Forest, id: &str) -> Result<(Policy, usize), Error> {
    let mut next = Some(id);
    let mut seen = BTreeSet::new();
    let mut effective = Policy {
        visibility: Visibility::Public,
        denied: BTreeSet::new(),
    };
    while let Some(key) = next {
        if !seen.insert(key) {
            return Err(Error::Cycle);
        }
        let domain = forest.get(key).ok_or(Error::Missing)?;
        effective.visibility = effective.visibility.max(domain.policy.visibility);
        effective
            .denied
            .extend(domain.policy.denied.iter().cloned());
        next = domain.parent.as_deref();
    }
    Ok((effective, seen.len()))
}

/// Preserve all inherited constraints when moving a subtree.
pub fn reparent(forest: &mut Forest, id: &str, parent: Option<String>) -> Result<(), Error> {
    let (policy, _) = resolve(forest, id)?;
    let previous = forest
        .insert(id.to_owned(), Domain { parent, policy })
        .ok_or(Error::Missing)?;
    if let Err(e) = resolve(forest, id) {
        forest.insert(id.to_owned(), previous);
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserve_restrictions_and_fail_closed() {
        let mut f = Forest::new();
        for n in 0..256 {
            f.insert(
                n.to_string(),
                Domain {
                    parent: (n != 0).then(|| (n - 1).to_string()),
                    policy: Policy {
                        visibility: if n == 0 {
                            Visibility::Restricted
                        } else {
                            Visibility::Public
                        },
                        denied: BTreeSet::from(["publish".to_owned()]),
                    },
                },
            );
        }
        let (before, depth) = resolve(&f, "255").unwrap();
        assert_eq!(depth, 256);
        assert_eq!(reparent(&mut f, "1", Some("255".into())), Err(Error::Cycle));
        reparent(&mut f, "128", None).unwrap();
        assert_eq!(resolve(&f, "255").unwrap().0, before);
        f.remove("128");
        assert_eq!(resolve(&f, "255"), Err(Error::Missing));
    }
}

mod identity;
mod terminology;
pub use identity::{allocate, merge_created, valid_id};
pub use terminology::{Lookup, lookup};

#[cfg(test)]
mod controls;
