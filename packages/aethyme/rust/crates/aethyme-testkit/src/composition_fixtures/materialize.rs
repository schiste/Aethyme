//! Writing a case into a fresh Git repository, one commit per tree.

use std::collections::BTreeMap;
use std::path::Path;

use super::git::{commit_dir, git};
use super::{BaseRef, CaseInput, ContributionCommits, Materialized, Writer};

impl CaseInput {
    /// Write this case into a new Git repository at `root/<case>-<scenario>`
    /// for one scenario. Every tree the scenario's history and bases need,
    /// and every retained contribution, is one commit; each contribution's
    /// result is parented on its exact base. Contributions in the
    /// scenario's `unretained` list are left out. Ids, refs
    /// (`refs/heads/fixture/<id>`) and commit messages are the neutral ids,
    /// and commits are deterministic.
    pub fn materialize(&self, scenario: &str, root: &Path) -> Materialized {
        let scenario = self.scenario(scenario);
        let repo = root.join(format!("{}-{}", self.case.to_lowercase(), scenario.id));
        std::fs::create_dir_all(&repo).expect("create fixture repo dir");
        git(&repo, &["init", "-q"]);
        let mut writer = Writer {
            case: self,
            repo: &repo,
            trees: BTreeMap::new(),
            contributions: BTreeMap::new(),
        };
        let baseline = writer.tree(&scenario.baseline);
        for contribution in &self.contributions {
            if !scenario.unretained.contains(&contribution.id) {
                writer.contribution(&contribution.id, &scenario.unretained);
            }
        }
        let mut accepted = Vec::new();
        let mut next = Some(scenario.baseline.as_str());
        while let Some(name) = next {
            let tree = &self.trees[name];
            if tree.accepted {
                accepted.push(writer.tree(name));
            }
            next = tree.parent.as_deref();
        }
        let contributions = writer.contributions;
        Materialized {
            repo,
            baseline,
            accepted,
            contributions,
        }
    }
}

impl Writer<'_> {
    fn tree(&mut self, name: &str) -> String {
        if let Some(commit) = self.trees.get(name) {
            return commit.clone();
        }
        let parent = self.case.trees[name]
            .parent
            .clone()
            .map(|parent| self.tree(&parent));
        let commit = commit_dir(
            self.repo,
            &self.case.tree_dir(name),
            parent.as_deref(),
            name,
        );
        git(
            self.repo,
            &["update-ref", &format!("refs/heads/fixture/{name}"), &commit],
        );
        self.trees.insert(name.to_owned(), commit.clone());
        commit
    }

    fn contribution(&mut self, id: &str, unretained: &[String]) -> String {
        if let Some(commits) = self.contributions.get(id) {
            return commits.result.clone();
        }
        let base = match &self.case.contribution(id).base {
            BaseRef::Tree(name) => self.tree(name),
            BaseRef::Contribution(base) => {
                assert!(
                    !unretained.contains(base),
                    "{}: {id} is based on unretained {base}",
                    self.case.case
                );
                self.contribution(base, unretained)
            }
        };
        let result = commit_dir(self.repo, &self.case.result_dir(id), Some(&base), id);
        git(
            self.repo,
            &["update-ref", &format!("refs/heads/fixture/{id}"), &result],
        );
        self.contributions.insert(
            id.to_owned(),
            ContributionCommits {
                base,
                result: result.clone(),
            },
        );
        result
    }
}
