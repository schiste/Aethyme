//! The sensitive response commands.

use super::*;

pub(in super::super) fn command(root: &Path, verb: &str, rest: &[&str]) -> Result<Output, Failure> {
    let mut store = open(root)?;
    match verb {
        "quarantine" => {
            let flags = SensitiveFlags::parse(
                rest,
                &["--incident", "--issuer", "--epoch", "--reason", "--scope"],
            )?;
            let scope = flags.one("--scope")?;
            if scope != "project" {
                return Err(Failure::usage("--scope must be exactly `project`"));
            }
            let result = response::quarantine(
                &mut store,
                flags.one("--incident")?,
                flags.one("--issuer")?,
                flags.one("--epoch")?,
                reason(flags.one("--reason")?)?,
            )
            .map_err(response_error)?;
            let digest = result.request_digest.clone();
            Ok((
                json!({
                    "schema":"aethyme.collab-sensitive-quarantine/experimental-v0",
                    "status":result,
                    "confirmation_digest":digest,
                    "authority":"trusted local OS operator; issuer label is audit text",
                    "purge_command":format!("aethyme collab sensitive purge --incident {} --confirm {}", flags.one("--incident")?, digest),
                }),
                format!(
                    "Project permanently quarantined under incident {}; confirm managed purge with digest {}\n",
                    flags.one("--incident")?,
                    digest
                ),
            ))
        }
        "status" => {
            let flags = SensitiveFlags::parse(rest, &["--incident"])?;
            let result =
                response::status(&store, flags.one("--incident")?).map_err(response_error)?;
            Ok((
                json!({"schema":"aethyme.collab-sensitive-status/experimental-v0","status":result}),
                format!("Sensitive response state: {}\n", result.state),
            ))
        }
        "purge" | "resume" => {
            let flags = SensitiveFlags::parse(rest, &["--incident", "--confirm"])?;
            let result = response::purge(
                &mut store,
                flags.one("--incident")?,
                flags.one("--confirm")?,
            )
            .map_err(response_error)?;
            let state = result.status.state.clone();
            let completed = result.completed;
            let schema = if verb == "resume" {
                "aethyme.collab-sensitive-resume/experimental-v0"
            } else {
                "aethyme.collab-sensitive-purge/experimental-v0"
            };
            Ok((
                json!({"schema":schema,"completed":completed,"status":result.status}),
                if completed {
                    format!(
                        "Managed collaboration-store purge completed; state {state}. External residuals remain listed.\n"
                    )
                } else {
                    format!(
                        "Managed purge did not complete; the project remains quarantined ({state}). Run status and reconcile listed blockers.\n"
                    )
                },
            ))
        }
        _ => Err(Failure::usage("unknown sensitive-response command")),
    }
}
