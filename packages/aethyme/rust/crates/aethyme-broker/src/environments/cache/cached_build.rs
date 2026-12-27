//! Reusing or running a cached component build.

use super::{
    BUILDS, CACHE_DIRECTORY, COMPLETE, HOLDERS, HolderRecord, OUTPUT, coalesce_wait, input_digest,
    io, is_worktree_subdirectory, materialize, output_of, publish_build, repository_dir, short,
};
use crate::environments::drivers::DriverContext;
use crate::environments::exec::{DriverError, append_log, run_hook};
use crate::environments::lifecycle::Lifecycle;
use std::path::PathBuf;
use std::time::Duration;

impl Lifecycle {
    pub fn cache_root(&self) -> PathBuf {
        self.root.join(CACHE_DIRECTORY)
    }

    /// Run `body` holding the cache key, failing if another holder keeps it
    /// past `COALESCE_WAIT`.
    ///
    /// While `body` runs, a holder record says who holds the key and until
    /// when (`hold_for`, the hook's timeout), so a waiter outlasts a long
    /// holder such as a prebuild instead of giving up after `COALESCE_WAIT`.
    pub(super) fn coalesce<T>(
        &mut self,
        repository: &str,
        key: &str,
        hold_for: Duration,
        body: impl FnOnce(&mut Self) -> Result<T, DriverError>,
    ) -> Result<T, DriverError> {
        let holders = self.root.join(HOLDERS);
        let wait = coalesce_wait(&holders, key, super::super::activity::now_ms());
        self.exclusive(repository, key, wait, |this| {
            let _holder = HolderRecord::hold(&holders, key, hold_for);
            body(this)
        })
        .unwrap_or_else(|| {
            Err(DriverError::Engine(format!(
                "cache key {key} is held by another process"
            )))
        })
    }

    /// Build a component, reusing the cached output for its input digest.
    pub(in crate::environments) fn cached_build(
        &mut self,
        ctx: &DriverContext<'_>,
    ) -> Result<(), DriverError> {
        let component = ctx.component;
        let Some(command) = component.commands.build.clone() else {
            return Ok(());
        };
        let Some(output) = output_of(component).filter(|_| !component.cache_inputs.is_empty())
        else {
            ctx.hook("build", &command)?;
            return Ok(());
        };
        if !is_worktree_subdirectory(output) {
            return Err(DriverError::Unsupported(format!(
                "{}: build output {output:?} must be a subdirectory of the worktree",
                component.name
            )));
        }
        let worktree = ctx.bindings.worktree.clone();
        let digest = input_digest(
            &worktree,
            "build",
            component,
            &command,
            &component.cache_inputs,
        )
        .map_err(DriverError::Unsupported)?;
        let repository = ctx.environment.repository.clone();
        let env_id = ctx.environment.env_id.clone();
        let entry = self
            .cache_root()
            .join(BUILDS)
            .join(repository_dir(&repository))
            .join(&component.name)
            .join(short(&digest));
        let key = format!("aethyme-env-build:{repository}:{}:{digest}", component.name);
        let log = ctx.phase_log("build");
        let target = worktree.join(output);
        let timeout = component.hook_timeout(ctx.hook_timeout);
        self.coalesce(&repository, &key, timeout, |this| {
            this.add_cache_use(&env_id, &entry)?;
            if entry.join(COMPLETE).exists() {
                materialize(&entry.join(OUTPUT), &target)
                    .map_err(io("materialize a cached build"))?;
                crate::warn_unrecorded(
                    "record cache use",
                    std::fs::write(entry.join(COMPLETE), b""),
                );
                append_log(
                    &log,
                    &format!(
                        "[aethyme] {}: build cache hit {}\n",
                        component.name,
                        short(&digest)
                    ),
                );
                return Ok(());
            }
            // Only the declared inputs: no per-environment bindings.
            run_hook(
                &format!("{}: build", component.name),
                &command,
                &worktree,
                &component.pass_env,
                &component.env,
                &log,
                timeout,
            )?;
            publish_build(&target, &entry, &key, output, &component.name)?;
            append_log(
                &log,
                &format!(
                    "[aethyme] {}: build cached {}\n",
                    component.name,
                    short(&digest)
                ),
            );
            Ok(())
        })
    }
}
