//! The advisory gate doctor.

use super::*;

pub(super) fn gates_doctor(parsed: &Parsed) -> Result<(), UsageError> {
    refuse_doctor_arguments(parsed)?;
    let cwd = std::env::current_dir()
        .map_err(|err| UsageError::Message(format!("cannot resolve cwd: {err}")))?;
    let checkout = crate::GitRepo::discover(&cwd)?;
    let report = if parsed.probe {
        crate::probe_gate_quality(&checkout, parsed.only.as_deref(), &CliGateDoctorProgress)?
    } else {
        crate::inspect_gate_quality(&checkout)?
    };
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        render_gate_doctor(&report);
    }
    Ok(())
}

fn refuse_doctor_arguments(parsed: &Parsed) -> Result<(), UsageError> {
    if parsed.positional.len() != 1 {
        return Err(UsageError::Message(
            "gates doctor does not accept positional arguments".into(),
        ));
    }
    if parsed.session.is_some() || parsed.all || parsed.no_cache {
        return Err(UsageError::Message(
            "gates doctor accepts --probe, --only <gate>, and --json; it does not use session, --all, or --no-cache"
                .into(),
        ));
    }
    if parsed.only.is_some() && !parsed.probe {
        return Err(UsageError::Message(
            "gates doctor --only <gate> requires --probe".into(),
        ));
    }
    Ok(())
}
