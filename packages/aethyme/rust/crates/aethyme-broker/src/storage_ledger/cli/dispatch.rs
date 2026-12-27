//! The `storage` subcommands and their usage text.

use super::*;

const USAGE: &str = "aethyme storage — what Aethyme stores on this host, and its budgets

  storage status [--json]   the ledger: per class bytes, entries, oldest,
                            budget, what is reclaimable now and why not;
                            reads the ledger only (milliseconds)
  storage run [--json]      one worker pass in the foreground: measure a few
                            entries, evict what is over budget or expired
  storage worker            the same pass, detached (started by broker
                            commands when a budget or floor is breached)
  storage adopt <dir>       make <dir> a storage root: writes the marker
                            file the worker requires before it inventories
                            a directory other than the host state and cache
  storage archives [--json] recovery archives: landed or not, created,
                            expires, kept
  storage janitor plan|run|status|service ...
                            the host janitor: tiered cleanup of regenerable
                            caches and idle agent scratch outside Aethyme's
                            own data (`storage janitor --help`)
  storage keep-archive <id> [--unkeep | --dismiss]
                            exempt an archive from expiry by age (a marker
                            beside it), or lift that; --dismiss lets an
                            archive holding unlanded work expire at its age
                            (by default such an archive is kept and named)

Budgets: defaults, overridden by <host state>/storage.toml [budget].
";

pub fn run(args: &[String]) -> u8 {
    if args.first().map(String::as_str) == Some("janitor") {
        return crate::host_janitor::cli(&args[1..]);
    }
    let json_output = args.iter().any(|arg| arg == "--json");
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        print!("{USAGE}");
        return crate::exit_status::SUCCESS;
    }
    match args.first().map(String::as_str) {
        None => {
            eprint!("{USAGE}");
            crate::exit_status::USAGE
        }
        Some("help") => {
            print!("{USAGE}");
            crate::exit_status::SUCCESS
        }
        Some("status") => status(json_output),
        Some("run") => match check::run_worker_pass() {
            Ok(ledger) => {
                let report = ledger.last_pass.clone().unwrap_or_default();
                if json_output {
                    println!(
                        "{}",
                        json!({"schema": "aethyme.storage-pass/v1", "pass": report})
                    );
                } else {
                    println!(
                        "storage pass: measured {}, evicted {} ({}), skipped {}",
                        report.measured.len(),
                        report.evicted.len(),
                        human(report.bytes_reclaimed),
                        report.skipped.len()
                    );
                    for line in &report.skipped {
                        println!("  kept {line}");
                    }
                }
                crate::exit_status::SUCCESS
            }
            Err(message) => {
                eprintln!("Error: {message}");
                crate::exit_status::FAILED
            }
        },
        Some("archives") => archives(json_output),
        Some("keep-archive") => {
            let Some(id) = args.get(1).filter(|arg| !arg.starts_with('-')) else {
                eprintln!("Error: storage keep-archive needs an archive id\n\n{USAGE}");
                return crate::exit_status::USAGE;
            };
            let Some(host_state) = crate::host_state::default_host_state_dir() else {
                eprintln!("Error: the host state directory cannot be resolved");
                return crate::exit_status::ENVIRONMENT;
            };
            if args.iter().any(|arg| arg == "--dismiss") {
                return match dismiss_archive(&host_state, id) {
                    Ok(path) => {
                        println!("dismissed (expires at its age): {}", path.display());
                        crate::exit_status::SUCCESS
                    }
                    Err(message) => {
                        eprintln!("Error: {message}");
                        crate::exit_status::REFUSED
                    }
                };
            }
            let unkeep = args.iter().any(|arg| arg == "--unkeep");
            match keep_archive(&host_state, id, !unkeep) {
                Ok(path) => {
                    println!(
                        "{} {}",
                        if unkeep { "no longer kept:" } else { "kept:" },
                        path.display()
                    );
                    crate::exit_status::SUCCESS
                }
                Err(message) => {
                    eprintln!("Error: {message}");
                    crate::exit_status::REFUSED
                }
            }
        }
        Some("adopt") => {
            let Some(target) = args.get(1).filter(|arg| !arg.starts_with('-')) else {
                eprintln!("Error: storage adopt needs a directory\n\n{USAGE}");
                return crate::exit_status::USAGE;
            };
            let Some(host_state) = crate::host_state::default_host_state_dir() else {
                eprintln!("Error: the host state directory cannot be resolved");
                return crate::exit_status::ENVIRONMENT;
            };
            match check::adopt(&host_state, Path::new(target)) {
                Ok(path) => {
                    println!("adopted {} as a storage root", path.display());
                    crate::exit_status::SUCCESS
                }
                Err(message) => {
                    eprintln!("Error: {message}");
                    crate::exit_status::REFUSED
                }
            }
        }
        Some("worker") => {
            // The detached storage worker: nobody waits on it.
            let _detached_worker = crate::file_lock::DetachedBackgroundWorker::enter();
            match check::run_worker_pass() {
                Ok(_) => crate::exit_status::SUCCESS,
                Err(_) => crate::exit_status::FAILED,
            }
        }
        Some(other) => {
            eprintln!("Error: unknown storage command {other:?}\n\n{USAGE}");
            crate::exit_status::USAGE
        }
    }
}
