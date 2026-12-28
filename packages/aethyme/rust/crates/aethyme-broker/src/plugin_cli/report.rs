//! Printing plugin status and the version skew warning.

use super::*;

impl SurfaceStatus {
    /// The surface's line in `aethyme plugin status`.
    pub(super) fn detail(&self) -> String {
        match (self.cli_present, &self.problem, &self.plugin_version) {
            (false, ..) => format!("{} not installed on this machine", self.surface.binary()),
            (true, Some(problem), _) => format!("could not check the plugin: {problem}"),
            (true, None, None) => "plugin not installed".to_string(),
            (true, None, Some(version)) => match self.enabled {
                Some(false) => format!("plugin {version} installed, DISABLED"),
                _ => format!("plugin {version} installed"),
            },
        }
    }
}

/// Render the skew warning, or `None` when there is nothing to warn
/// about. Separated from printing so the wording is testable.
///
/// The verdict follows the probe; the floor supplies the remedy, since
/// "upgrade" is only actionable with a version attached to it.
pub(super) fn floor_verdict(cli: &ResolvedCli, installed_anywhere: bool) -> Option<String> {
    let state = if installed_anywhere {
        "the installed plugin is inert"
    } else {
        "the plugin would be inert once installed"
    };
    match cli.answers_hook {
        Some(true) => None,
        Some(false) => {
            let found = cli.version.as_deref().unwrap_or("the `aethyme` on PATH");
            Some(format!(
                "{found} does not serve `aethyme hook`, so {state}: its hooks reach \
                 that CLI, get nothing back, and stay silent. Upgrade the `aethyme` \
                 on PATH to {MIN_HOOK_CLI_VERSION} or later."
            ))
        }
        None => Some(format!(
            "no `aethyme` on PATH, so {state}: the shim exits early when it cannot \
             find one. Install {MIN_HOOK_CLI_VERSION} or later."
        )),
    }
}

pub(super) fn print_status(cli: &ResolvedCli, statuses: &[SurfaceStatus]) -> u8 {
    let pair = install_health::resolve_pair();
    println!("Hook floor:  aethyme >= {MIN_HOOK_CLI_VERSION}");
    match (&cli.path, &cli.version) {
        (Some(path), Some(version)) => println!("On PATH:     {version}  ({})", path.display()),
        (Some(path), None) => println!("On PATH:     unreadable version  ({})", path.display()),
        _ => println!("On PATH:     no `aethyme` found"),
    }
    println!(
        "             serves `hook`: {}",
        match cli.answers_hook {
            Some(true) => "yes",
            Some(false) => "no",
            None => "n/a",
        }
    );
    println!("This binary: aethyme {}", env!("CARGO_PKG_VERSION"));
    println!(
        "Engine pair: {}",
        match &pair {
            PairState::Aligned(build) => format!("matched ({build})"),
            PairState::Split { router, engine } =>
                format!("SPLIT — aethyme {router}, aethyme-engine-cli {engine}"),
            PairState::EngineMissing => "aethyme-engine-cli not on PATH".to_string(),
            PairState::Unknown => "unreadable".to_string(),
        }
    );
    println!();
    for status in statuses {
        println!(
            "{:<12} {}",
            format!("{}:", status.surface.label()),
            status.detail()
        );
    }

    let installed_anywhere = statuses.iter().any(SurfaceStatus::installed);
    let floor = floor_verdict(cli, installed_anywhere);
    let pair_problem = install_health::pair_warning(&pair);
    if floor.is_some() || pair_problem.is_some() {
        println!();
    }
    for warning in floor.iter().chain(pair_problem.iter()) {
        eprintln!("warning: {warning}");
    }
    // Nonzero only when something is actually installed and therefore actually
    // broken. A machine that has not installed the plugin is not in a failed
    // state -- but a split pair is broken whether or not the plugin is there,
    // because every command run against it is already running mismatched
    // binaries.
    u8::from((floor.is_some() && installed_anywhere) || pair_problem.is_some())
}

pub(super) fn status_json(cli: &ResolvedCli, statuses: &[SurfaceStatus]) -> serde_json::Value {
    let pair = install_health::resolve_pair();
    serde_json::json!({
        "hook_floor": MIN_HOOK_CLI_VERSION,
        "this_binary": env!("CARGO_PKG_VERSION"),
        "engine_pair": match &pair {
            PairState::Aligned(build) => serde_json::json!({"state": "aligned", "build": build}),
            PairState::Split { router, engine } => serde_json::json!({
                "state": "split", "router": router, "engine": engine,
            }),
            PairState::EngineMissing => serde_json::json!({"state": "engine_missing"}),
            PairState::Unknown => serde_json::json!({"state": "unknown"}),
        },
        "engine_pair_warning": install_health::pair_warning(&pair),
        "path_cli": {
            "path": cli.path.as_ref().map(|path| path.display().to_string()),
            "version": cli.version,
            "answers_hook": cli.answers_hook,
            "version_meets_floor": cli.meets_floor(),
        },
        "surfaces": statuses
            .iter()
            .map(|status| serde_json::json!({
                "surface": status.surface.binary(),
                "cli_present": status.cli_present,
                "plugin_version": status.plugin_version,
                "enabled": status.enabled,
                "problem": status.problem,
            }))
            .collect::<Vec<_>>(),
    })
}
