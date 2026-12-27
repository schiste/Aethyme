//! Cached build entries and jobs that fill them.

use super::{
    BUILDS, BuildJob, COMPLETE, is_worktree_subdirectory, output_of, publish_build, repository_dir,
    short,
};
use crate::environments::exec::{DriverError, run_hook_until};
use crate::environments::lifecycle::Lifecycle;
use std::path::PathBuf;

impl Lifecycle {
    /// The entry and exclusive key of one build digest.
    fn build_entry(&self, repository: &str, component: &str, digest: &str) -> (PathBuf, String) {
        let entry = self
            .cache_root()
            .join(BUILDS)
            .join(repository_dir(repository))
            .join(component)
            .join(short(digest));
        let key = format!("aethyme-env-build:{repository}:{component}:{digest}");
        (entry, key)
    }

    /// Whether the build for `digest` is published.
    pub fn build_exists(&self, repository: &str, component: &str, digest: &str) -> bool {
        self.build_entry(repository, component, digest)
            .0
            .join(COMPLETE)
            .is_file()
    }

    /// Build and publish the output for `digest` unless it is already
    /// published, under the digest's exclusive key, so a concurrent `env up`
    /// waits for it. Returns whether this call built it. The build runs with
    /// the component's `env` only, as `env up`'s cached build does.
    pub fn ensure_build_job(
        &mut self,
        job: BuildJob<'_>,
        digest: &str,
    ) -> Result<bool, DriverError> {
        let component = job.component;
        let (Some(command), Some(output)) =
            (component.commands.build.clone(), output_of(component))
        else {
            return Err(DriverError::Unsupported(format!(
                "{} declares no cacheable build",
                component.name
            )));
        };
        if !is_worktree_subdirectory(output) {
            return Err(DriverError::Unsupported(format!(
                "{}: build output {output:?} must be a subdirectory of the worktree",
                component.name
            )));
        }
        let (entry, key) = self.build_entry(job.repository, &component.name, digest);
        let target = job.worktree.join(output);
        self.coalesce(job.repository, &key, job.timeout, |_| {
            if entry.join(COMPLETE).exists() {
                return Ok(false);
            }
            let mut never = || None;
            run_hook_until(
                &format!("{}: build", component.name),
                &command,
                job.worktree,
                &component.pass_env,
                &component.env,
                &job.log,
                job.timeout,
                job.stop.unwrap_or(&mut never),
            )?;
            publish_build(&target, &entry, &key, output, &component.name)?;
            Ok(true)
        })
    }
}
