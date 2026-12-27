//! Help and option parsing of the planning subcommands.

use super::*;

/// Explicitly requested help, so it goes to stdout with exit 0.
pub(super) fn print_update_help() {
    println!(
        "aethyme update — paired-binary updates (installer-managed installs also update automatically)"
    );
    println!();
    println!("Usage:");
    println!("  aethyme update check [--json] [--refresh]");
    println!(
        "  aethyme update plan [--channel stable|preview] [--version X.Y.Z] [--json] [--refresh]"
    );
    println!("  aethyme update execute --confirm <manifest-sha256> [--json] [<signature>]");
    println!(
        "  aethyme update apply [--channel stable|preview] [--version X.Y.Z] [--json] [<signature>]"
    );
    println!("  aethyme self-update ...    same as `aethyme update apply ...`");
    println!();
    println!("apply plans and executes in one step: it prints the plan, then installs it");
    println!("with that plan's manifest digest. execute and apply verify the release");
    println!("manifest's Sigstore signature whenever cosign is on PATH; <signature> is");
    println!("--require-signature (fail without cosign) or --no-verify-signature. The");
    println!("archive is checked against the manifest's SHA-256, both binaries must report");
    println!("the release version, and the pair is switched together or not at all.");
    println!();
    println!(
        "The release manifest is cached for {}h; --refresh bypasses the cache, and",
        update_cache::DEFAULT_TTL_SECONDS / 3600
    );
    println!("AETHYME_UPDATE_CACHE_TTL_SECONDS=0 disables it. Only the answer is cached:");
    println!("the plan is recomputed every run, so a reinstall shows up immediately.");
    println!();
    println!("Installer-managed installs update themselves in the background at most once");
    println!("per 10 minutes per host; AETHYME_AUTO_UPDATE=off disables that.");
    println!();
    println!("Homebrew installs are updated with `brew upgrade aethyme`.");
    println!("After either binary update, run `aethyme upgrade plan` in each enrolled repository.");
}

pub(super) fn parse_check_options(args: &[String]) -> Result<(bool, bool), String> {
    let mut json = false;
    let mut refresh = false;
    for argument in args {
        match argument.as_str() {
            "--json" => json = true,
            "--refresh" => refresh = true,
            other => {
                return Err(format!(
                    "update check: unknown option {other}; accepts --json and --refresh"
                ));
            }
        }
    }
    Ok((json, refresh))
}

pub(super) fn parse_plan_options(
    command: &str,
    args: &[String],
    accepts_signature: bool,
) -> Result<PlanOptions, String> {
    let mut options = PlanOptions {
        channel: UpdateChannel::Stable,
        json: false,
        refresh: false,
        version: None,
        signature: None,
    };
    let mut index = 0;
    while index < args.len() {
        if accepts_signature && let Some(mode) = signature_flag(&args[index]) {
            set_signature_mode(&mut options.signature, mode, command)?;
            index += 1;
            continue;
        }
        match args[index].as_str() {
            "--json" => {
                options.json = true;
                index += 1;
            }
            "--refresh" => {
                options.refresh = true;
                index += 1;
            }
            "--channel" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| format!("{command}: --channel requires a value"))?;
                options.channel = value
                    .parse()
                    .map_err(|error: UpdateError| error.to_string())?;
                index += 2;
            }
            "--version" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| format!("{command}: --version requires a value"))?;
                let value = value.strip_prefix('v').unwrap_or(value);
                Version::parse(value)
                    .map_err(|_| format!("{command}: invalid --version {value:?}"))?;
                options.version = Some(value.to_string());
                index += 2;
            }
            other => return Err(format!("{command}: unknown option {other}")),
        }
    }
    Ok(options)
}
