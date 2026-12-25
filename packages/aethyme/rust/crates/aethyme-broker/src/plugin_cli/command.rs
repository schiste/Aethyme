//! Running the plugin subcommands.

use super::*;

fn run_steps(steps: &[Step], dry_run: bool) -> Result<(), String> {
    for step in steps {
        if dry_run {
            println!("would run: {}   # {}", step.rendered(), step.purpose);
            continue;
        }
        println!("+ {}", step.rendered());
        let status = Command::new(&step.argv[0]).args(&step.argv[1..]).status();
        let ok = matches!(&status, Ok(status) if status.success());
        if !ok && !step.tolerate_failure {
            return Err(format!("`{}` failed", step.rendered()));
        }
    }
    Ok(())
}

pub fn run(args: &[String]) -> u8 {
    let action = args.first().map(String::as_str).unwrap_or("");
    let rest = if args.is_empty() { &[][..] } else { &args[1..] };
    match action {
        "status" => {
            let cli = resolved_cli();
            let statuses: Vec<SurfaceStatus> =
                Surface::ALL.iter().copied().map(surface_status).collect();
            if has_flag(rest, "--json") {
                println!("{}", status_json(&cli, &statuses));
                return 0;
            }
            print_status(&cli, &statuses)
        }
        "install" | "remove" => {
            let surfaces = match selected_surfaces(rest) {
                Ok(surfaces) => surfaces,
                Err(message) => {
                    eprintln!("aethyme plugin: {message}");
                    return 2;
                }
            };
            let dry_run = has_flag(rest, "--dry-run");
            let source =
                flag_value(rest, "--source").unwrap_or_else(|| DEFAULT_MARKETPLACE_SOURCE.into());

            // A surface whose CLI is absent is skipped, not failed: the
            // default is "both", and most machines have one.
            let present: Vec<Surface> = surfaces
                .iter()
                .copied()
                .filter(|surface| dry_run || resolve_on_path(surface.binary()).is_some())
                .collect();
            if present.is_empty() {
                eprintln!(
                    "aethyme plugin: none of the selected surfaces are installed on this machine"
                );
                return 1;
            }

            for surface in present {
                let steps = if action == "install" {
                    plan_install(surface, &source)
                } else {
                    plan_remove(surface)
                };
                println!("{}:", surface.label());
                if let Err(message) = run_steps(&steps, dry_run) {
                    eprintln!("aethyme plugin: {message}");
                    return 1;
                }
                println!();
            }

            if dry_run || action == "remove" {
                return 0;
            }
            // The install itself can succeed into a state that does
            // nothing, so say so here rather than leaving it to be
            // discovered as silence.
            let cli = resolved_cli();
            if let Some(warning) = floor_verdict(&cli, true) {
                eprintln!("warning: {warning}");
            }
            0
        }
        "-h" | "--help" | "help" | "" => {
            print_help(true);
            0
        }
        other => {
            eprintln!("aethyme plugin: unknown action '{other}'");
            print_help(false);
            2
        }
    }
}

/// Help goes to stdout when asked for and to stderr beside a usage error.
fn print_help(to_stdout: bool) {
    let text = format!(
        "aethyme plugin — install the agent-surface plugin and check the CLI behind it

Usage: aethyme plugin <action> [options]

Actions:
  install     register the marketplace and install the plugin
  remove      uninstall the plugin and forget the marketplace
  status      report the plugin, the CLI on PATH, and the hook floor

Options:
  --surface codex|claude|all   default: all surfaces present on this machine
  --source <path|owner/repo>   default: {DEFAULT_MARKETPLACE_SOURCE}
  --dry-run                    print the commands without running them
  --json                       machine-readable status

`status` exits nonzero when the plugin is installed but the `aethyme`
on PATH is older than {MIN_HOOK_CLI_VERSION}, which makes its hooks inert.
"
    );
    if to_stdout {
        print!("{text}");
    } else {
        eprint!("{text}");
    }
}
