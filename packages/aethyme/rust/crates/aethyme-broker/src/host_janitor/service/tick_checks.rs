//! Checking that a tick is the scheduled one.

use super::*;

/// Refuse a scheduled tick that is not the installed service's: when the
/// service's generation is in the environment, the plan must load, match it
/// and name the running executable as its router. Without the variable the
/// tick is a manual run (allowed).
pub fn verify_scheduled_tick() -> io::Result<()> {
    let Some(generation) = std::env::var_os(ENV_GENERATION) else {
        return Ok(());
    };
    let home = home()?;
    let (plan, _) =
        load(&home, uid())?.ok_or_else(|| invalid("no janitor service plan is installed"))?;
    if generation.to_str() != Some(plan.generation.as_str()) {
        return Err(invalid(format!(
            "the service tick's generation is not the installed plan's; run `{REFRESH_COMMAND}`"
        )));
    }
    if executable(&std::env::current_exe()?)? != plan.router {
        return Err(invalid(
            "the service tick is not running from the plan's pinned router",
        ));
    }
    Ok(())
}
