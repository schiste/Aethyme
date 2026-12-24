//! The lifecycle of a fixture.

use std::time::Duration;

use super::super::compile::{CompileContext, CompiledEnvironment, EnvironmentOwner, compile};
use super::super::lifecycle::{Lifecycle, LifecycleError, UpOptions};
use super::super::spec::HostEnvironmentsFile;
use super::super::store::{EnvironmentRecord, EnvironmentStore};
use super::fixture::Fixture;
use crate::broker::gate_trust::environment::approve_for_host_state;
use crate::resources::HostResourceCoordinator;

impl Fixture {
    pub(super) fn lifecycle(&self) -> Lifecycle {
        let host = self.temp.path();
        Lifecycle {
            store: EnvironmentStore::open(&host.join("environments.db")).unwrap(),
            coordinator: HostResourceCoordinator::open(&host.join("host.db")).unwrap(),
            root: host.join("environments"),
            holder_pid: None,
            hook_timeout: Duration::from_secs(20),
            actor: "test".into(),
        }
    }

    /// Profile `p` of the checkout's file, as `env up` compiles it.
    pub(super) fn snapshot(&self) -> CompiledEnvironment {
        let file = super::super::load_repository_file(&self.repo)
            .unwrap()
            .unwrap()
            .value
            .unwrap_or_else(|d| panic!("{}", d.render()));
        let fingerprint = crate::console::worktree_fingerprint(&self.repo);
        compile(
            &file,
            &HostEnvironmentsFile::default(),
            "p",
            "t",
            &CompileContext {
                repository: "repo-test".into(),
                owner: EnvironmentOwner::Worktree {
                    fingerprint: fingerprint.clone(),
                },
                worktree_fingerprint: fingerprint,
                source_commit: None,
                source_dirty: false,
                source_digest: String::new(),
            },
        )
        .unwrap()
    }

    pub(super) fn up(&self) -> Result<EnvironmentRecord, LifecycleError> {
        let main_root = crate::git::GitRepo::discover(&self.repo)
            .and_then(|repo| repo.main_root())
            .unwrap();
        self.lifecycle().up(
            &self.snapshot(),
            &self.repo,
            Some(&main_root),
            None,
            &UpOptions {
                wait: Duration::from_secs(2),
                reconfigure: false,
                recreate: Vec::new(),
            },
        )
    }

    /// What a person approving the checkout's file records.
    pub(super) fn approve(&self) {
        let components = self.snapshot().components;
        approve_for_host_state(self.temp.path(), &self.repo, &components);
    }
}
