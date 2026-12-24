//! The subcommands that install.

use super::*;

pub(super) fn parse_execute_options(
    args: &[String],
) -> Result<(String, bool, SignatureMode), String> {
    let mut confirmation = None;
    let mut json = false;
    let mut signature = None;
    let mut index = 0;
    while index < args.len() {
        if let Some(mode) = signature_flag(&args[index]) {
            set_signature_mode(&mut signature, mode, "update execute")?;
            index += 1;
            continue;
        }
        match args[index].as_str() {
            "--json" => {
                json = true;
                index += 1;
            }
            "--confirm" => {
                confirmation = Some(
                    args.get(index + 1)
                        .ok_or("update execute: --confirm requires a value")?
                        .clone(),
                );
                index += 2;
            }
            other => return Err(format!("update execute: unknown option {other}")),
        }
    }
    let confirmation = confirmation.ok_or("update execute requires --confirm <manifest-sha256>")?;
    validate_digest(&confirmation, "confirmation")?;
    Ok((confirmation, json, signature.unwrap_or(SignatureMode::Auto)))
}

/// The detached half of automatic updates: ask the official release feed now
/// (the manifest cache is bypassed; `auto_update` already rate-limited this
/// call), and install through the same path as `update apply` when the
/// installer-managed pair is behind. Unlike a manual apply, nothing here fails
/// open: a release-source override is refused and the manifest signature is
/// required, so an unattended install never runs on checksums alone.
pub(super) fn run_auto_apply() -> Result<(), String> {
    use crate::auto_update as auto;
    let release_override = std::env::var(auto::RELEASE_SOURCE_OVERRIDE_VARIABLE).ok();
    if let Err(refusal) =
        auto::check_auto_apply(release_override.as_deref(), cosign_on_path().is_some())
    {
        crate::phase_telemetry::add(refusal.counter(), Duration::ZERO);
        return Err(refusal.message().into());
    }
    let (plan, _fetch) = {
        let _span = crate::phase_telemetry::span("self_update_check");
        resolve_update_plan(UpdateChannel::Stable, true, None)?
    };
    if plan.action != UpdateAction::ExecuteInstallerUpdate {
        return Ok(());
    }
    persist_update_plan(&plan)?;
    let _span = crate::phase_telemetry::span("self_update_applied");
    execute_confirmed_update_with(&plan.manifest_sha256, auto::AUTO_SIGNATURE_MODE)
        .map(|_| ())
        .inspect_err(|error| {
            if auto::is_unverified_refusal(error) {
                crate::phase_telemetry::add(auto::Refusal::Unverified.counter(), Duration::ZERO);
            }
        })
}

/// `update apply`: plan and execute in one command, the supported upgrade
/// path (`aethyme self-update`). The plan is printed first and executed with
/// its own manifest digest, so everything `execute` checks still applies.
pub(super) fn run_apply(args: &[String]) -> Result<(), String> {
    if args
        .iter()
        .any(|argument| argument == "--help" || argument == "-h")
    {
        print_update_help();
        return Ok(());
    }
    let options = parse_plan_options("update apply", args, true)?;
    let (plan, fetch) =
        resolve_update_plan(options.channel, options.refresh, options.version.as_deref())?;
    match plan.action {
        UpdateAction::ExecuteInstallerUpdate => {}
        UpdateAction::UpToDate => {
            return render_plan(&plan, options.json, false, None, &fetch);
        }
        UpdateAction::RefuseDowngrade => {
            return Err(format!(
                "refusing to downgrade from {} to {}",
                plan.current_version, plan.target_version
            ));
        }
        _ => {
            return Err(match &plan.recommended_command {
                Some(command) => format!(
                    "this installation is managed by {:?}; update it with `{command}`",
                    plan.installation.method
                ),
                None => format!(
                    "this installation ({:?}) cannot be updated in place: {}",
                    plan.installation.method, plan.installation.explanation
                ),
            });
        }
    }
    if !options.json {
        render_plan(&plan, false, false, None, &fetch)?;
    }
    persist_update_plan(&plan)?;
    let report = execute_confirmed_update_with(
        &plan.manifest_sha256,
        options.signature.unwrap_or(SignatureMode::Auto),
    )?;
    render_execution(&report, options.json)
}

pub(super) fn run_bootstrap(args: &[String]) -> Result<(), String> {
    let mut payload = None;
    let mut install_dir = None;
    let mut manifest_path = None;
    let mut target = None;
    let mut index = 0;
    while index < args.len() {
        let flag = args[index].as_str();
        let value = args
            .get(index + 1)
            .ok_or_else(|| format!("update bootstrap: {flag} requires a value"))?;
        match flag {
            "--payload" => payload = Some(PathBuf::from(value)),
            "--install-dir" => install_dir = Some(PathBuf::from(value)),
            "--manifest" => manifest_path = Some(PathBuf::from(value)),
            "--target" => target = Some(value.clone()),
            _ => return Err(format!("update bootstrap: unknown option {flag}")),
        }
        index += 2;
    }
    let report = bootstrap_install(
        &payload.ok_or("update bootstrap requires --payload")?,
        &install_dir.ok_or("update bootstrap requires --install-dir")?,
        &manifest_path.ok_or("update bootstrap requires --manifest")?,
        &target.ok_or("update bootstrap requires --target")?,
    )?;
    println!(
        "Installed Aethyme {} ({}) to {}",
        report.installed_version,
        report.installed_target,
        report
            .router_path
            .parent()
            .unwrap_or(Path::new("."))
            .display()
    );
    println!("Next: {}", report.repository_next_action);
    Ok(())
}
