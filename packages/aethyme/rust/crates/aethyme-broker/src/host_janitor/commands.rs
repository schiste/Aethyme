//! The production pass and the status command.

use super::*;

pub(super) fn production_pass(
    host_state: &Path,
    mode: Mode,
    scheduled: bool,
) -> Result<PassReport, PassError> {
    let policy = Policy::load(host_state).map_err(PassError::Failed)?;
    let roots = Roots::resolve(&policy).map_err(PassError::Failed)?;
    let uid = uid();
    let home = roots.home.clone();
    let mut free = |path: &Path| crate::disk_headroom::available_bytes(path);
    let mut cwds = || scratch::process_cwds(uid, Duration::from_secs(30));
    let mut tool = |program: &Path, args: &[&str], timeout: Duration| {
        toolgc::run_bounded(program, args, timeout, &home)
    };
    let mut notify = |text: &str| toolgc::notify(text);
    // The service runs the installer-managed pair, so children match it.
    let own = std::env::current_exe()
        .map_err(|error| PassError::Failed(format!("resolve this executable: {error}")))?;
    let mut repository = |path: &Path, args: &[&str], timeout: Duration| {
        toolgc::run_bounded_in(&own, args, timeout, &home, Some(path))
    };
    let mut toolchain_evidence = |deadline: Instant| toolchains::Evidence {
        pins: match toolgc::resolve("git", &toolgc::search_path(&home)) {
            Some(git) => {
                let ever: Vec<PathBuf> = repositories::ever_recorded(host_state)
                    .into_iter()
                    .collect();
                let recorded = repositories::recorded(host_state);
                toolchains::pins(&home, &recorded, &ever, &git, deadline)
            }
            None => Err("git was not found".into()),
        },
        open: scratch::process_paths(uid, "cwd,txt,mem", Duration::from_secs(30)),
    };
    let mut memory_critical = || crate::checkout_trash::sample_host_pressure().memory_critical;
    let mut seams = Seams {
        now_ms: crate::storage_ledger::now_ms(),
        free: &mut free,
        cwds: &mut cwds,
        tool: &mut tool,
        notify: &mut notify,
        repository: &mut repository,
        memory_critical: &mut memory_critical,
        live_scratch: scratch::live_aethyme_scratch(),
        toolchain_evidence: &mut toolchain_evidence,
        tool_path: toolgc::search_path(&roots.home),
    };
    pass(
        PassInputs {
            host_state,
            policy: &policy,
            roots: &roots,
            mode,
            scheduled,
        },
        &mut seams,
    )
}

pub(super) fn status(host_state: &Path, json_output: bool) -> u8 {
    let receipt = receipt::read(host_state);
    let policy = Policy::load(host_state);
    let legacy = service::legacy_service();
    if json_output {
        print_json(&json!({
            "schema": "aethyme.host-janitor-status/v1",
            "receipt": receipt,
            "config": {
                "path": host_state.join(policy::CONFIG_FILE),
                "valid": policy.is_ok(),
                "error": policy.as_ref().err(),
                "policy": policy.as_ref().ok(),
            },
            "legacy_service": legacy,
        }));
        return crate::exit_status::SUCCESS;
    }
    match &receipt.last_tick {
        Some(tick) => println!(
            "last tick: {} ms ago, tier {}, {:?}",
            crate::storage_ledger::now_ms().saturating_sub(tick.at_unix_ms),
            tick.tier.number(),
            tick.decision
        ),
        None => println!("last tick: none recorded"),
    }
    match receipt.last_routine_unix_ms {
        Some(at) => println!(
            "last routine: {} h ago",
            crate::storage_ledger::now_ms().saturating_sub(at) / 3_600_000
        ),
        None => println!("last routine: never"),
    }
    if let Some(pass) = &receipt.last_pass {
        print_pass(pass);
    }
    if let Some(error) = &receipt.last_error {
        println!("Error (last attempt): {error}");
    }
    if let Err(error) = &policy {
        println!("Error: janitor.toml is invalid, passes refuse to run: {error}");
    }
    if let Some(legacy) = legacy {
        println!("Warning: {}", legacy.advice);
    }
    crate::exit_status::SUCCESS
}
