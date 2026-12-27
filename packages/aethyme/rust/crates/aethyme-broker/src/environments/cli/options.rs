//! Parsing env command options.

use super::{Failure, Options};
use crate::exit_status;
use std::path::PathBuf;

pub(in crate::environments) fn parse_options(
    command: &str,
    rest: &[String],
) -> Result<Options, Failure> {
    let usage = |message: String| Failure {
        code: "usage",
        message,
        next_action: "run `aethyme env --help`".into(),
        exit: exit_status::USAGE,
    };
    let mut options = Options {
        json: false,
        repo: None,
        profile: None,
        positional: Vec::new(),
        all: false,
        ensure: false,
        tail: 50,
        phase: None,
        last_run: false,
        limit: 200,
        wait_seconds: 300,
        reconfigure: false,
        recreate: Vec::new(),
        components: Vec::new(),
        retry: false,
        abandon: false,
        reason: None,
        pin_seconds: None,
        range: None,
        force: false,
        ram_fraction: super::super::metrics::DEFAULT_RAM_FRACTION,
        act: false,
        run: false,
        name: None,
    };
    let number = |value: Option<&String>, flag: &str| -> Result<usize, Failure> {
        value
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|n| (1..=10_000).contains(n))
            .ok_or_else(|| usage(format!("{flag} needs a number from 1 to 10000")))
    };
    let mut args = rest.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--json" => options.json = true,
            "--repo" => {
                options.repo = Some(PathBuf::from(
                    args.next()
                        .ok_or_else(|| usage("--repo needs a path".into()))?,
                ))
            }
            "--wait" if matches!(command, "up" | "wake" | "shared") => {
                options.wait_seconds = number(args.next(), "--wait")? as u64
            }
            "--reconfigure" if command == "up" => options.reconfigure = true,
            "--recreate" if command == "up" => options.recreate.push(
                args.next()
                    .ok_or_else(|| usage("--recreate needs a component name".into()))?
                    .clone(),
            ),
            "--component" if command == "up" => options.components.push(
                args.next()
                    .ok_or_else(|| usage("--component needs a component name".into()))?
                    .clone(),
            ),
            "--retry" if command == "destroy" => options.retry = true,
            "--abandon" if command == "destroy" => options.abandon = true,
            "--for" if command == "pin" => {
                options.pin_seconds = Some(
                    args.next()
                        .and_then(|v| v.parse::<u64>().ok())
                        .filter(|n| (60..=86_400).contains(n))
                        .ok_or_else(|| usage("--for needs seconds from 60 to 86400".into()))?,
                )
            }
            "--force" if command == "shared" => options.force = true,
            "--all" if command == "cache" => options.all = true,
            "--act" if command == "budgets" => options.act = true,
            "--run" if command == "prebuild" => options.run = true,
            "--name" if command == "prebuild" => {
                options.name = Some(
                    args.next()
                        .ok_or_else(|| usage("--name needs a prebuild name".into()))?
                        .clone(),
                )
            }
            "--ram-fraction" if command == "calibrate" => {
                options.ram_fraction = args
                    .next()
                    .and_then(|v| v.parse::<f64>().ok())
                    .filter(|f| *f > 0.0 && *f <= 1.0)
                    .ok_or_else(|| usage("--ram-fraction needs a number in (0, 1]".into()))?
            }
            "--range" if command == "infer" => {
                options.range = Some(
                    args.next()
                        .ok_or_else(|| usage("--range needs a revision range".into()))?
                        .clone(),
                )
            }
            "--reason" if matches!(command, "destroy" | "pin" | "up") => {
                options.reason = Some(
                    args.next()
                        .ok_or_else(|| usage("--reason needs text".into()))?
                        .clone(),
                )
            }
            "--profile" if matches!(command, "plan" | "up") => {
                options.profile = Some(
                    args.next()
                        .ok_or_else(|| usage("--profile needs a name".into()))?
                        .clone(),
                )
            }
            "--all" if command == "list" => options.all = true,
            "--ensure" if command == "supervise" => options.ensure = true,
            "--tail" if command == "logs" => options.tail = number(args.next(), "--tail")?,
            "--phase" if command == "logs" => {
                let phase = args
                    .next()
                    .ok_or_else(|| usage("--phase needs a phase".into()))?;
                if phase.as_str() != super::super::logs::RUN_PHASE
                    && !super::super::logs::HOOK_PHASES.contains(&phase.as_str())
                {
                    return Err(usage(format!(
                        "--phase {phase:?}: pass run or one of {}",
                        super::super::logs::HOOK_PHASES.join(", ")
                    )));
                }
                options.phase = Some(phase.clone());
            }
            "--run" if command == "logs" => match args.next().map(String::as_str) {
                Some("last") => options.last_run = true,
                other => {
                    return Err(usage(format!(
                        "--run {}: only `last` is supported",
                        other.unwrap_or("<missing>")
                    )));
                }
            },
            "--limit" if command == "history" => options.limit = number(args.next(), "--limit")?,
            positional
                if !positional.starts_with('-')
                    && matches!(
                        command,
                        "status"
                            | "history"
                            | "logs"
                            | "down"
                            | "destroy"
                            | "park"
                            | "wake"
                            | "restart"
                            | "touch"
                            | "pin"
                            | "unpin"
                            | "shared"
                            | "cache"
                    )
                    && options.positional.len()
                        < if matches!(command, "logs" | "shared" | "restart") {
                            2
                        } else {
                            1
                        } =>
            {
                options.positional.push(positional.to_string())
            }
            other => {
                return Err(usage(format!(
                    "unexpected argument {other:?} for env {command}"
                )));
            }
        }
    }
    Ok(options)
}
