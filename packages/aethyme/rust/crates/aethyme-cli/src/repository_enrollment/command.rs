//! `deploy plan` and `deploy execute`.

use super::*;

pub fn run(args: &[String]) -> u8 {
    match run_inner(args) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("aethyme deploy: {error}");
            1
        }
    }
}

fn run_inner(args: &[String]) -> Result<(), String> {
    let action = args.first().map(String::as_str).unwrap_or("plan");
    if args
        .iter()
        .any(|argument| matches!(argument.as_str(), "--help" | "-h"))
    {
        print_usage();
        return Ok(());
    }
    let mut repo = PathBuf::from(".");
    let mut json = false;
    let mut diff = false;
    let mut confirm = None;
    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "--repo" => {
                repo = PathBuf::from(args.get(index + 1).ok_or("--repo requires a path")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            "--diff" => {
                diff = true;
                index += 1;
            }
            "--confirm" => {
                confirm = Some(
                    args.get(index + 1)
                        .ok_or("--confirm requires a plan digest")?
                        .clone(),
                );
                index += 2;
            }
            option => return Err(format!("unknown first-enrollment option {option}")),
        }
    }
    match action {
        "plan" => {
            if confirm.is_some() {
                return Err("deploy plan does not accept --confirm".into());
            }
            if diff {
                let (plan, migration_diff) = build_plan_with_diff(&repo)?;
                print!("{}", render_change_inventory(&plan, &migration_diff));
            } else if json {
                let plan = build_plan(&repo)?;
                println!(
                    "{}",
                    serde_json::to_string_pretty(&plan).map_err(|error| error.to_string())?
                );
            } else {
                let plan = build_plan(&repo)?;
                render_plan(&plan);
            }
        }
        "execute" => {
            if diff {
                return Err("--diff is available only for deploy plan".into());
            }
            let report = execute(
                &repo,
                confirm
                    .as_deref()
                    .ok_or("deploy execute requires --confirm <plan-sha256>")?,
            )?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?
                );
            } else {
                println!("First enrollment published: {}", report.publication_sha);
                println!("Queue entry: {}", report.queue_entry_id);
                println!("Session: {}", report.enrollment_session_id);
                println!(
                    "Local main synchronized: {}",
                    report.local_main_synchronized
                );
                println!("Preservation evidence:");
                for preserved in &report.preservation_refs {
                    println!("  {} -> {}", preserved.ref_name, preserved.target_sha);
                }
                println!("Journal: {}", report.journal_path);
            }
        }
        other => {
            return Err(format!(
                "expected deploy plan or deploy execute, found {other:?}"
            ));
        }
    }
    Ok(())
}

fn print_usage() {
    println!("Usage:");
    println!("  aethyme deploy plan [--repo <path>] [--diff|--json]");
    println!("  aethyme deploy execute [--repo <path>] --confirm <plan-sha256> [--json]");
}
