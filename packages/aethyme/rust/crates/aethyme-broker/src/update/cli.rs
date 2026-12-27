//! The `update` command and its signature flag.

use super::*;

pub fn run_update_cli(args: &[String]) -> u8 {
    match run_update_cli_inner(args) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("Error: {error}");
            1
        }
    }
}

fn run_update_cli_inner(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("--help" | "-h") | None => {
            print_update_help();
            Ok(())
        }
        Some("check") => {
            let (json, refresh) = parse_check_options(&args[1..])?;
            let (plan, fetch) = resolve_update_plan(UpdateChannel::Stable, refresh, None)?;
            render_plan(&plan, json, false, None, &fetch)
        }
        Some("plan") => {
            let options = parse_plan_options("update plan", &args[1..], false)?;
            let (plan, fetch) =
                resolve_update_plan(options.channel, options.refresh, options.version.as_deref())?;
            let saved_to = persist_update_plan(&plan)?;
            render_plan(&plan, options.json, true, saved_to.as_deref(), &fetch)
        }
        Some("execute") => {
            let (confirmation, json, signature) = parse_execute_options(&args[1..])?;
            let report = execute_confirmed_update_with(&confirmation, signature)?;
            render_execution(&report, json)
        }
        Some("apply") => run_apply(&args[1..]),
        // Started detached by `auto_update::maybe_start_background`; not in help.
        Some("__auto") => run_auto_apply(),
        Some("bootstrap") => run_bootstrap(&args[1..]),
        Some(other) => Err(format!(
            "unsupported update subcommand {other:?}; use check, plan, execute, or apply"
        )),
    }
}

/// `--require-signature` / `--verify-signature` and `--no-verify-signature`,
/// as `install.sh` spells them. Returns `None` for any other argument.
pub(super) fn signature_flag(argument: &str) -> Option<SignatureMode> {
    match argument {
        "--require-signature" | "--verify-signature" => Some(SignatureMode::Require),
        "--no-verify-signature" => Some(SignatureMode::Off),
        _ => None,
    }
}

pub(super) fn set_signature_mode(
    current: &mut Option<SignatureMode>,
    mode: SignatureMode,
    command: &str,
) -> Result<(), String> {
    if current.is_some_and(|existing| existing != mode) {
        return Err(format!(
            "{command}: --no-verify-signature conflicts with --require-signature"
        ));
    }
    *current = Some(mode);
    Ok(())
}
