//! Creating cached templates.

use super::{
    EnsuredTemplate, TEMPLATE_ID_VARIABLE, TemplateJob, TemplateMarker, io, short, template_digest,
};
use crate::environments::drivers::DriverContext;
use crate::environments::exec::{DriverError, run_hook_until};
use crate::environments::lifecycle::Lifecycle;

impl Lifecycle {
    /// Make sure the component's template for its current input digest
    /// exists. Returns the template id for `AETHYME_ENV_TEMPLATE_ID`.
    pub(in crate::environments) fn ensure_template(
        &mut self,
        ctx: &DriverContext<'_>,
    ) -> Result<Option<String>, DriverError> {
        let component = ctx.component;
        let worktree = ctx.bindings.worktree.clone();
        let Some(digest) =
            template_digest(&worktree, component).map_err(DriverError::Unsupported)?
        else {
            return Ok(None);
        };
        let ensured = self.ensure_template_job(
            TemplateJob {
                repository: &ctx.environment.repository,
                component,
                worktree: &worktree,
                vars: ctx.vars(),
                log: ctx.phase_log("template"),
                timeout: component.hook_timeout(ctx.hook_timeout),
                env_id: Some(&ctx.environment.env_id),
                keep: component.template_keep,
                stop: None,
            },
            &digest,
        )?;
        Ok(Some(ensured.id))
    }

    /// Make sure the template for `digest` exists, building it under the
    /// digest's exclusive key when it does not. Concurrent `env up` calls and
    /// prebuilds of one digest build it once; a failed hook leaves no marker,
    /// so the previous template stays the one in use.
    pub fn ensure_template_job(
        &mut self,
        job: TemplateJob<'_>,
        digest: &str,
    ) -> Result<EnsuredTemplate, DriverError> {
        let component = job.component;
        let (Some(command), Some(destroy)) = (
            component.commands.template.clone(),
            component.commands.template_destroy.clone(),
        ) else {
            return Err(DriverError::Unsupported(format!(
                "{} declares no template",
                component.name
            )));
        };
        let id = short(digest).to_string();
        let (marker, key) = self.template_marker(job.repository, &component.name, digest);
        let built = self.coalesce(job.repository, &key, job.timeout, |this| {
            if let Some(env_id) = job.env_id {
                this.add_cache_use(env_id, &marker)?;
            }
            if marker.exists() {
                return Ok(false);
            }
            let mut vars = job.vars;
            vars.insert(TEMPLATE_ID_VARIABLE.into(), id.clone());
            let mut never = || None;
            run_hook_until(
                &format!("{}: template", component.name),
                &command,
                job.worktree,
                &component.pass_env,
                &vars,
                &job.log,
                job.timeout,
                job.stop.unwrap_or(&mut never),
            )?;
            if let Some(parent) = marker.parent() {
                std::fs::create_dir_all(parent).map_err(io("create the template index"))?;
            }
            let record = TemplateMarker {
                template_id: id.clone(),
                template_destroy: destroy.clone(),
                env: component.env.clone(),
                pass_env: component.pass_env.clone(),
                key: key.clone(),
                created_at: super::super::activity::now_ms(),
                keep: job.keep,
            };
            let bytes = serde_json::to_vec(&record)
                .map_err(std::io::Error::other)
                .map_err(io("encode a template marker"))?;
            std::fs::write(&marker, bytes).map_err(io("record a template"))?;
            Ok(true)
        })?;
        let pruned = match job.keep {
            Some(keep) if built => {
                self.prune_templates_keeping(job.repository, &component.name, keep)
                    .evicted
            }
            _ => Vec::new(),
        };
        Ok(EnsuredTemplate {
            id,
            digest: digest.to_string(),
            built,
            pruned,
        })
    }
}
