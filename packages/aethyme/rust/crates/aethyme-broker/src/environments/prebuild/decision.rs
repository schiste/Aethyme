//! Deciding what to build and when.

use super::{Decision, PrebuildState, gate};
use crate::environments::compile::CompiledComponent;
use crate::environments::spec::{PrebuildArtifact, PrebuildSpec};

/// What a prebuild builds for its component.
pub fn artifact_of(
    spec: &PrebuildSpec,
    component: &CompiledComponent,
) -> Result<PrebuildArtifact, String> {
    let has_template = component.commands.template.is_some();
    let has_build = component.commands.build.is_some() && !component.cache_inputs.is_empty();
    match spec.artifact {
        Some(PrebuildArtifact::Template) if has_template => Ok(PrebuildArtifact::Template),
        Some(PrebuildArtifact::Build) if has_build => Ok(PrebuildArtifact::Build),
        None if has_template => Ok(PrebuildArtifact::Template),
        None if has_build => Ok(PrebuildArtifact::Build),
        _ => Err(format!(
            "{} declares no {} to prebuild",
            component.name,
            match spec.artifact {
                Some(PrebuildArtifact::Build) => "cacheable build (build + cache_inputs + output)",
                Some(PrebuildArtifact::Template) | None => "template or cacheable build",
            }
        )),
    }
}

/// The pure decision for a tip whose digest is known. `force` builds a
/// missing template whatever the gate and the last failure say.
pub fn decide(
    state: &PrebuildState,
    digest: &str,
    exists: bool,
    gate: Result<(), String>,
    force: bool,
) -> Decision {
    if exists {
        Decision::Published
    } else if force {
        Decision::Build
    } else if state.failed_digest.as_deref() == Some(digest) {
        Decision::Held
    } else {
        match gate {
            Ok(()) => Decision::Build,
            Err(reason) => Decision::Wait(reason),
        }
    }
}

/// Minutes after local midnight.
pub fn local_minutes(now_ms: i64) -> u16 {
    #[cfg(unix)]
    {
        let seconds = (now_ms / 1000) as libc::time_t;
        // SAFETY: `localtime_r` writes only into `tm`, which outlives the
        // call; a null return leaves it unused.
        unsafe {
            let mut tm: libc::tm = std::mem::zeroed();
            if !libc::localtime_r(&seconds, &mut tm).is_null() {
                return (tm.tm_hour * 60 + tm.tm_min) as u16;
            }
        }
    }
    ((now_ms / 60_000).rem_euclid(24 * 60)) as u16
}
