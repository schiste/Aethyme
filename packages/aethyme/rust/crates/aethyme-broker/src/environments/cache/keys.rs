//! Keys of cached builds and templates.

use super::{input_digest, output_of};
use crate::environments::compile::CompiledComponent;
use std::path::Path;

/// The build digest of a cacheable component (`build` + `cache_inputs` + an
/// output directory), exactly as `env up` computes it; `None` otherwise.
pub fn build_digest(
    worktree: &Path,
    component: &CompiledComponent,
) -> Result<Option<String>, String> {
    let Some(command) = component.commands.build.as_deref() else {
        return Ok(None);
    };
    if component.cache_inputs.is_empty() || output_of(component).is_none() {
        return Ok(None);
    }
    input_digest(
        worktree,
        "build",
        component,
        command,
        &component.cache_inputs,
    )
    .map(Some)
}

/// The template digest of a component in `worktree`, exactly as `env up`
/// computes it; `None` when the component declares no template.
pub fn template_digest(
    worktree: &Path,
    component: &CompiledComponent,
) -> Result<Option<String>, String> {
    let (Some(command), Some(_)) = (
        component.commands.template.as_deref(),
        component.commands.template_destroy.as_deref(),
    ) else {
        return Ok(None);
    };
    input_digest(
        worktree,
        "template",
        component,
        command,
        &component.template_inputs,
    )
    .map(Some)
}
