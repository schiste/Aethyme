use super::*;

/// `aethyme mcp hub serve <directory>`: the hub process `connect` starts.
pub(super) fn run_hub(args: &[String]) -> u8 {
    if args.first().is_some_and(|command| command == "service") {
        return super::super::hub_service::run(&args[1..]);
    }
    let launchd = args.len() == 3 && args[2] == "--launchd";
    let hub_args = if launchd { &args[..2] } else { args };
    let [command, directory] = hub_args else {
        return report_error(
            false,
            "usage",
            "use `aethyme mcp hub serve|launch <directory>` (started by `connect`)",
            exit_status::USAGE,
        );
    };
    if command == "launch" {
        return match super::super::hub_client::launch(std::path::Path::new(directory)) {
            Ok(()) => exit_status::SUCCESS,
            Err(error) => {
                eprintln!("aethyme mcp hub: {error}");
                exit_status::ENVIRONMENT
            }
        };
    }
    if command != "serve" {
        return report_error(
            false,
            "usage",
            "hub commands are `serve` and `launch`",
            exit_status::USAGE,
        );
    }
    let mut config = super::super::hub::HubConfig::production(std::path::Path::new(directory));
    // Outside every sandbox: never run what a client sends. Clients attach
    // by name instead, and the hub resolves trusted configuration itself.
    config.accept_client_commands = !launchd;
    if launchd {
        config.trusted = Some(super::super::hub_trust::TrustedAttach::production());
    }
    // A hub that is itself unsandboxed (the launchd agent, or a hub an
    // unsandboxed `connect` started) must not serve a sandboxed peer: the
    // check runs on every attach. A hub started inside a sandbox shares it
    // with its clients and cannot do that check meaningfully.
    if super::super::hub_trust::hub_checks_peers(
        launchd,
        crate::sandbox_context::current_process_sandboxed(),
    ) {
        config.peers = Some(std::sync::Arc::new(super::super::hub_trust::SystemPeers));
    }
    // Every Git command this process runs (repository discovery, source
    // identity) ignores the fsmonitor and hooks a repository configures.
    if launchd {
        crate::git::harden_git_for_this_process();
    }
    super::super::open_files::raise_limit();
    match super::super::hub::serve(config) {
        Ok(()) => exit_status::SUCCESS,
        Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
            eprintln!("aethyme mcp hub: {error}");
            exit_status::REFUSED
        }
        Err(error) => {
            eprintln!("aethyme mcp hub: {error}");
            exit_status::ENVIRONMENT
        }
    }
}
