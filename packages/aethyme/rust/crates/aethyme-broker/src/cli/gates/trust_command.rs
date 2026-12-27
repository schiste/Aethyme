//! `broker advanced trust`.

use super::*;

/// `aethyme broker advanced trust [status]`. Never opens (or creates) the broker
/// database for the check itself: trust is host state.
pub(in super::super) fn run_trust_command(parsed: &Parsed) -> Result<(), UsageError> {
    use crate::broker::gate_trust;

    let status_only = match parsed.positional.as_slice() {
        [] => false,
        [action] if action == "status" => true,
        _ => {
            return Err(UsageError::Message(
                "trust accepts no arguments other than `status`".into(),
            ));
        }
    };
    let dir = match parsed.repository.as_deref() {
        Some(path) => PathBuf::from(path),
        None => std::env::current_dir()
            .map_err(|err| UsageError::Message(format!("cannot resolve cwd: {err}")))?,
    };
    let status = gate_trust::status(&dir)?;
    if status_only {
        if parsed.json {
            out!("{}", serde_json::to_string_pretty(&status)?);
        } else {
            render_trust_sources(&status.sources);
            out!("record: {}", status.record_path);
            match &status.next_action {
                Some(next) => out!("not trusted; next: {next}"),
                None => out!("trusted"),
            }
        }
        return Ok(());
    }
    let pending = status
        .sources
        .iter()
        .filter(|source| !source.trusted)
        .cloned()
        .collect::<Vec<_>>();
    // Recording trust substitutes for the interactive prompt, so the escape is
    // honoured only for a throwaway repository. `status.repository` is the
    // checkout whose commands are about to be approved.
    let escape = gate_trust::test_escape_enabled_for_a_repository(Path::new(&status.repository));
    if !pending.is_empty() && !escape {
        use std::io::IsTerminal as _;
        if !std::io::stdin().is_terminal() {
            return Err(UsageError::Exit {
                message: format!(
                    "refusing to trust without an interactive terminal: approving the \
                     commands a repository runs is a human decision, and agents run without \
                     a terminal. Run `{}` yourself in a terminal.",
                    gate_trust::trust_command(Path::new(&status.repository))
                ),
                code: crate::exit_status::REFUSED,
            });
        }
        eprintln!(
            "Repository {} defines these commands. Aethyme runs them as you when an agent \
             submits, runs gates, commits, or prepares a session:",
            status.repository
        );
        render_environment_note(&pending);
        for source in &pending {
            eprintln!(
                "\n{} policy sha256 {}:",
                source.source, source.policy.policy_sha256
            );
            for command in &source.policy.commands {
                eprintln!(
                    "  [{}] {}: {}",
                    command.source, command.name, command.command
                );
            }
        }
        eprint!("\nTrust these commands on this machine? [y/N] ");
        let mut answer = String::new();
        std::io::stdin()
            .read_line(&mut answer)
            .map_err(|err| UsageError::Message(format!("cannot read the answer: {err}")))?;
        if !matches!(answer.trim(), "y" | "Y" | "yes" | "YES" | "Yes") {
            return Err(UsageError::Exit {
                message: "not trusted; nothing was recorded".into(),
                code: crate::exit_status::REFUSED,
            });
        }
    }
    let source = if pending.is_empty() || !escape {
        "interactive"
    } else {
        "test_escape"
    };
    let report = gate_trust::trust(&dir, source, &status.sources)?;
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        render_trust_sources(&report.sources);
        if report.recorded.is_empty() {
            out!("Nothing to record: every policy that runs commands was already trusted.");
        } else {
            out!(
                "Trusted {} policy digest(s) for {}.",
                report.recorded.len(),
                report.repository
            );
        }
    }
    Ok(())
}

pub(in super::super) fn render_trust_sources(sources: &[crate::broker::gate_trust::PolicySource]) {
    if sources.is_empty() {
        out!("This repository defines no gate or prepare commands.");
    }
    for source in sources {
        out!(
            "{} policy {} ({}):",
            source.source,
            source.policy.policy_sha256,
            if source.trusted {
                "trusted"
            } else {
                "not trusted"
            }
        );
        for command in &source.policy.commands {
            out!(
                "  [{}] {}: {}",
                command.source,
                command.name,
                command.command
            );
        }
    }
}

/// Said before the prompt when environment commands are among them.
fn render_environment_note(pending: &[crate::broker::gate_trust::PolicySource]) {
    if pending.iter().any(|source| !source.units.is_empty()) {
        eprintln!(
            "Environment commands also run when an environment is started, woken or \
             redeployed. Approval covers their text, not the scripts they call."
        );
    }
}
