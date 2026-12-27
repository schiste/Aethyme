use super::*;

pub(super) fn run_trust(args: &[String]) -> u8 {
    let options = match parse_options(args, &["--json", "--repo", "--yes", "--digest"]) {
        Ok(options) => options,
        Err(message) => {
            return report_error(json_requested(args), "usage", &message, exit_status::USAGE);
        }
    };
    if options.yes != options.digest.is_some() {
        return report_error(
            options.json,
            "usage",
            "--yes needs --digest <sha256> (the digest this command prints), and --digest needs --yes",
            exit_status::USAGE,
        );
    }
    let start = match &options.repo {
        Some(path) => std::path::PathBuf::from(path),
        None => match std::env::current_dir() {
            Ok(cwd) => cwd,
            Err(error) => {
                return report_error(
                    options.json,
                    "caller_cwd_unavailable",
                    &format!("the current directory is unavailable: {error}"),
                    exit_status::ENVIRONMENT,
                );
            }
        },
    };
    let Some((checkout, anchor)) = config::repository_anchor(&start) else {
        return report_error(
            options.json,
            "not_a_repository",
            &format!("{} is not inside a Git checkout", start.display()),
            exit_status::REFUSED,
        );
    };
    let path = checkout.join(config::REPOSITORY_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) => {
            return report_error(
                options.json,
                "no_repository_file",
                &format!("{}: {error}", path.display()),
                exit_status::REFUSED,
            );
        }
    };
    let Ok(text) = String::from_utf8(bytes.clone()) else {
        return report_error(
            options.json,
            "invalid_repository_file",
            &format!("{} is not UTF-8", path.display()),
            exit_status::REFUSED,
        );
    };
    let Some(directory) = super::super::host_directory() else {
        return report_error(
            options.json,
            "host_state_unavailable",
            "the host state directory cannot be resolved, so trust cannot be recorded",
            exit_status::ENVIRONMENT,
        );
    };
    let (entries, errors) = config::parse_and_validate(
        &text,
        &path,
        config::Scope::Repository,
        Some(&anchor),
        &GitCheckouts,
    );
    let sha256 = super::super::trust::file_digest(&bytes);

    // Show what would be trusted before anything is recorded.
    let declared: Vec<Value> = entries
        .iter()
        .map(|entry| {
            json!({
                "name": entry.name,
                "argv": entry.argv,
                "cwd": entry.cwd,
                "env_file": entry.env_file,
                "env_inherit": entry.env_inherit,
                "env_allow": entry.env_allow,
            })
        })
        .collect();
    if !options.json {
        println!(
            "{} (sha256 {sha256}) for repository {} declares:",
            path.display(),
            anchor.identity
        );
        for entry in &entries {
            println!("  {}", entry.name);
            println!("    argv: {}", shell_words(&entry.argv));
            if let Some(cwd) = &entry.cwd {
                println!("    cwd: {}", cwd.display());
            }
            if let Some(env_file) = &entry.env_file {
                println!("    env_file: {}", env_file.display());
            }
            println!(
                "    env_inherit: {}; env_allow: {}",
                serde_name(&entry.env_inherit),
                if entry.env_allow.is_empty() {
                    "(none)".to_string()
                } else {
                    entry.env_allow.join(", ")
                }
            );
        }
        for error in &errors {
            println!("  refused (never runs): {error}");
        }
    }

    // Approval: an interactive confirmation, or --yes with the digest shown,
    // so a non-interactive caller must have read this output.
    let approval = match &options.digest {
        Some(digest) if *digest == sha256 => Ok("digest"),
        Some(_) => Err((
            "digest_mismatch",
            format!(
                "--digest does not match the file's sha256 {sha256}; review the entries above \
                 and pass the digest they were printed with"
            ),
        )),
        None => confirm_on_terminal(&sha256),
    };
    let approval = match approval {
        Ok(approval) => approval,
        Err((code, message)) => {
            if options.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "schema": TRUST_SCHEMA,
                        "path": path,
                        "repository": anchor.identity,
                        "sha256": sha256,
                        "trusted": false,
                        "reason": code,
                        "entries": declared,
                        "errors": errors,
                    }))
                    .unwrap_or_default()
                );
            }
            eprintln!("aethyme mcp: not trusted: {message}");
            return exit_status::REFUSED;
        }
    };
    if let Err(error) =
        super::super::trust::record(&directory, &anchor.identity, &sha256, &path, approval)
    {
        return report_error(
            options.json,
            "trust_not_recorded",
            &format!("could not record trust: {error}"),
            exit_status::ENVIRONMENT,
        );
    }
    if options.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "schema": TRUST_SCHEMA,
                "path": path,
                "repository": anchor.identity,
                "sha256": sha256,
                "trusted": true,
                "approval": approval,
                "entries": declared,
                "errors": errors,
            }))
            .unwrap_or_default()
        );
    } else {
        println!("Trusted ({approval}). Any change to this file needs `aethyme mcp trust` again.");
    }
    exit_status::SUCCESS
}

/// Ask on the terminal; refuse when there is none.
pub(super) fn confirm_on_terminal(sha256: &str) -> Result<&'static str, (&'static str, String)> {
    use std::io::{BufRead, IsTerminal, Write};
    if !(std::io::stdin().is_terminal() && std::io::stderr().is_terminal()) {
        return Err((
            "confirmation_required",
            format!(
                "no terminal to confirm on; after reviewing the entries, run again with \
                 --yes --digest {sha256}"
            ),
        ));
    }
    eprint!("Trust this file on this host? Type yes to confirm: ");
    let _flushed = std::io::stderr().flush();
    let mut answer = String::new();
    if std::io::stdin().lock().read_line(&mut answer).is_err() || answer.trim() != "yes" {
        return Err(("declined", "the confirmation was not given".to_string()));
    }
    Ok("terminal")
}
