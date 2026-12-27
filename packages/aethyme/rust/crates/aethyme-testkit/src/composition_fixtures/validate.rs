//! Refusing a case whose metadata does not hang together.

use super::{BaseRef, CaseInput};

impl CaseInput {
    pub(super) fn validate(&self) {
        let known = |id: &str| self.contributions.iter().any(|c| c.id == id);
        for (name, tree) in &self.trees {
            assert!(
                self.tree_dir(name).is_dir(),
                "{}: tree {name} has no directory",
                self.case
            );
            if let Some(parent) = &tree.parent {
                assert!(
                    self.trees.contains_key(parent),
                    "{}: tree {name} parent {parent}",
                    self.case
                );
            }
        }
        for (index, contribution) in self.contributions.iter().enumerate() {
            assert!(
                !self.contributions[..index]
                    .iter()
                    .any(|c| c.id == contribution.id),
                "{}: duplicate contribution {}",
                self.case,
                contribution.id
            );
            assert!(
                self.result_dir(&contribution.id).is_dir(),
                "{}: {} has no result",
                self.case,
                contribution.id
            );
            match &contribution.base {
                BaseRef::Tree(name) => {
                    assert!(self.trees.contains_key(name), "{}: base {name}", self.case)
                }
                BaseRef::Contribution(id) => assert!(known(id), "{}: base {id}", self.case),
            }
            for id in contribution
                .requires
                .iter()
                .chain(&contribution.derived_from)
                .chain(&contribution.revision_of)
            {
                assert!(
                    known(id),
                    "{}: {} names unknown {id}",
                    self.case,
                    contribution.id
                );
            }
        }
        for scenario in &self.scenarios {
            let label = format!("{}/{}", self.case, scenario.id);
            assert!(
                self.trees
                    .get(&scenario.baseline)
                    .is_some_and(|tree| tree.accepted),
                "{label}: baseline"
            );
            let request = &scenario.request;
            assert_ne!(
                request.compose.is_empty(),
                request.subtract.is_none(),
                "{label}: compose xor subtract"
            );
            assert_eq!(
                scenario.orders.is_empty(),
                request.subtract.is_some(),
                "{label}: orders iff compose"
            );
            let mut named: Vec<&String> = request
                .compose
                .iter()
                .chain(&request.deliveries)
                .chain(&scenario.unretained)
                .chain(scenario.orders.iter().flatten())
                .collect();
            if let Some(subtract) = &request.subtract {
                named.extend(
                    std::iter::once(&subtract.from)
                        .chain(&subtract.remove)
                        .chain(&subtract.keep),
                );
            }
            for id in named {
                assert!(known(id), "{label}: names unknown {id}");
            }
        }
    }
}
