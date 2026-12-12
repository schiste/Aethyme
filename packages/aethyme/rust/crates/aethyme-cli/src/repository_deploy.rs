//! Canonical repository enrollment: broker scaffold plus embedded agent policy.

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Deploy,
    Verify,
    Bridge,
}

struct Options {
    action: Action,
    repo: PathBuf,
    force: bool,
    generated_only: bool,
    local_only: bool,
    with_graph: bool,
    graph_repository: Option<String>,
}

pub fn run(args: &[String]) -> u8 {
    if matches!(args.first().map(String::as_str), Some("plan" | "execute")) {
        return crate::repository_enrollment::run(args);
    }
    if args
        .iter()
        .any(|argument| matches!(argument.as_str(), "--help" | "-h"))
    {
        print_usage();
        return 0;
    }
    let options = match parse_args(args) {
        Ok(parsed) => parsed,
        Err(message) => {
            eprintln!("aethyme deploy: {message}");
            print_usage();
            return 2;
        }
    };

    let repo = match std::fs::canonicalize(&options.repo) {
        Ok(repo) if repo.is_dir() => repo,
        Ok(_) => {
            eprintln!(
                "aethyme deploy: {} is not a directory",
                options.repo.display()
            );
            return 2;
        }
        Err(error) => {
            eprintln!(
                "aethyme deploy: resolve {}: {error}",
                options.repo.display()
            );
            return 2;
        }
    };

    if options.generated_only {
        let code = run_generated_only(&repo, options.action, options.force);
        if options.action == Action::Deploy {
            warn_primary_checkout_left_modified(&repo);
        }
        return code;
    }
    if options.action == Action::Bridge {
        return install_bridge(&repo);
    }
    if options.local_only && options.with_graph {
        eprintln!(
            "aethyme deploy: --with-graph requires canonical deployment because authoritative graph fragments and the engine pin must be committed; local-only activation remains graph-free"
        );
        return 2;
    }
    if options.local_only {
        return if options.action == Action::Verify {
            verify_local_repository(&repo)
        } else {
            let deployed = deploy_local_repository(&repo, options.force);
            warn_broken_hooks_path(&repo);
            deployed
        };
    }
    if options.action == Action::Verify {
        return verify_repository(&repo);
    }

    let scaffold = in_repo(&repo, || {
        aethyme_broker::cli::run_resolved(&["scaffold".to_string()])
    });
    if scaffold != 0 {
        return scaffold;
    }
    if options.with_graph {
        let repository = match graph_repository(&repo, options.graph_repository.as_deref()) {
            Ok(repository) => repository,
            Err(error) => {
                eprintln!("aethyme deploy: {error}");
                return 1;
            }
        };
        if let Err(error) = enroll_graph(&repo, &repository) {
            eprintln!("aethyme deploy: {error}");
            return 1;
        }
    }
    let gates = in_repo(&repo, || {
        aethyme_broker::cli::run_resolved(&["gates".to_string(), "draft".to_string()])
    });
    if gates != 0 {
        return gates;
    }

    let mut deploy_args = vec![
        "deploy".to_string(),
        "--repo".to_string(),
        repo.display().to_string(),
    ];
    if options.force {
        deploy_args.push("--force".to_string());
    }
    let deployed = aethyme_enhance::cli::run(&deploy_args);
    if deployed != 0 {
        return deployed;
    }
    if let Err(error) = crate::repository_upgrade::write_current_marker(
        &repo,
        crate::repository_upgrade::RepositoryMode::Canonical,
    ) {
        eprintln!("aethyme deploy: write repository schema marker: {error}");
        return 1;
    }

    let verified = verify_repository(&repo);
    if verified == 0 {
        print_artifact_ownership();
        print_readiness_followup();
    }
    warn_broken_hooks_path(&repo);
    warn_primary_checkout_left_modified(&repo);
    verified
}

/// A deploy writes where it runs. Run in the primary checkout of a broker
/// repository, whose changes reach the default branch only through session
/// worktrees, its output is never committed from there: it stays modified
/// and keeps the main-checkout sync from moving those paths until the same
/// bytes are committed or the files are restored. Say so, with the steps.
fn warn_primary_checkout_left_modified(repo: &Path) {
    let Ok(checkout) = aethyme_broker::GitRepo::discover(repo) else {
        return;
    };
    let is_primary = checkout
        .main_root()
        .ok()
        .and_then(|root| root.canonicalize().ok())
        .is_some_and(|root| repo.canonicalize().ok().as_deref() == Some(root.as_path()));
    if !is_primary || !repo.join(".aethyme/broker.db").exists() {
        return;
    }
    let Ok(dirty) = checkout.tracked_dirty_paths() else {
        return;
    };
    let generated = dirty
        .iter()
        .filter(|path| {
            aethyme_enhance::deploy::is_generated_artifact_path(path)
                || path.as_str() == ".aethyme/config.toml"
        })
        .collect::<Vec<_>>();
    if generated.is_empty() {
        return;
    }
    eprintln!(
        "warning: this deploy ran in the repository's primary checkout and left {} generated file(s) modified there; nothing commits from the primary checkout, so they stay modified until the same output is committed through a session worktree (`aethyme broker start ...`, then `aethyme deploy --generated-only --repo <worktree>` there, and merge it). The main-checkout sync replaces them once it can prove they are unedited generator output; edits belong in .aethyme/overrides/.",
        generated.len()
    );
}

/// Warn, never repair: a `core.hooksPath` naming a missing or hook-less
/// directory makes git skip every hook, including the gates this
/// deployment just enrolled, and nothing else reports it.
fn warn_broken_hooks_path(repo: &Path) {
    if let Some(finding) = aethyme_broker::hooks::inspect_hooks_path(repo) {
        eprintln!("warning: {}", finding.message());
        eprintln!("  resolved: {}", finding.resolved);
        eprintln!("  fix: {}", finding.fix);
    }
}

/// A broken agent MCP config does not fail verification: it lives in the
/// user's home, not in the repository. Read-only.
fn warn_broken_mcp_configs(repo: &Path) {
    for finding in aethyme_broker::mcp_config_hygiene::inspect_for_repository(repo) {
        let owner = finding
            .owner
            .as_deref()
            .map(|owner| format!(" ({owner})"))
            .unwrap_or_default();
        eprintln!(
            "warning: MCP server {} in {} [{}]: {} {} {}{owner}",
            finding.server,
            finding.config_file,
            finding.scope,
            finding.field,
            finding.path,
            finding.problem()
        );
        eprintln!(
            "  fix: point the entry at a stable checkout, then restart the agents that loaded it (Codex has no MCP reload)"
        );
    }
}

fn verify_repository(repo: &Path) -> u8 {
    if let Err(error) = crate::repository_upgrade::verify_current_marker(
        repo,
        crate::repository_upgrade::RepositoryMode::Canonical,
    ) {
        eprintln!("aethyme deploy verify: {error}");
        return 1;
    }
    let verified = aethyme_enhance::cli::run(&[
        "verify".to_string(),
        "--repo".to_string(),
        repo.display().to_string(),
    ]);
    if verified != 0 {
        return verified;
    }
    warn_broken_mcp_configs(repo);
    in_repo(repo, || {
        aethyme_broker::cli::run_resolved(&["certify".to_string()])
    })
}

fn parse_args(args: &[String]) -> Result<Options, String> {
    let mut action = Action::Deploy;
    let mut repo = PathBuf::from(".");
    let mut force = false;
    let mut generated_only = false;
    let mut local_only = false;
    let mut with_graph = false;
    let mut graph_repository = None;
    let mut index = 0;
    match args.first().map(String::as_str) {
        Some("verify") => {
            action = Action::Verify;
            index += 1;
        }
        Some("bridge") => {
            action = Action::Bridge;
            index += 1;
        }
        _ => {}
    }
    while index < args.len() {
        match args[index].as_str() {
            "--repo" => {
                let value = args.get(index + 1).ok_or("--repo requires a directory")?;
                repo = PathBuf::from(value);
                index += 2;
            }
            "--force" if action == Action::Deploy => {
                force = true;
                index += 1;
            }
            "--generated-only" if action != Action::Bridge => {
                generated_only = true;
                index += 1;
            }
            "--local-only" if action != Action::Bridge => {
                local_only = true;
                index += 1;
            }
            "--with-graph" if action == Action::Deploy => {
                with_graph = true;
                index += 1;
            }
            "--graph-repository" if action == Action::Deploy => {
                let value = args
                    .get(index + 1)
                    .ok_or("--graph-repository requires owner/name")?;
                graph_repository = Some(value.clone());
                index += 2;
            }
            option if option.starts_with('-') => {
                return Err(format!("unknown option {option}"));
            }
            value => return Err(format!("unexpected argument {value}")),
        }
    }
    if graph_repository.is_some() && !with_graph {
        return Err("--graph-repository requires --with-graph".into());
    }
    if generated_only && (local_only || with_graph || graph_repository.is_some()) {
        return Err(
            "--generated-only cannot be combined with --local-only or graph options".into(),
        );
    }
    Ok(Options {
        action,
        repo,
        force,
        generated_only,
        local_only,
        with_graph,
        graph_repository,
    })
}

fn in_repo(repo: &Path, operation: impl FnOnce() -> u8) -> u8 {
    let original = match std::env::current_dir() {
        Ok(path) => path,
        Err(error) => {
            eprintln!("aethyme deploy: resolve current directory: {error}");
            return 1;
        }
    };
    if let Err(error) = std::env::set_current_dir(repo) {
        eprintln!("aethyme deploy: enter {}: {error}", repo.display());
        return 1;
    }
    let code = operation();
    if let Err(error) = std::env::set_current_dir(&original) {
        eprintln!(
            "aethyme deploy: restore current directory {}: {error}",
            original.display()
        );
        return 1;
    }
    code
}

fn print_usage() {
    println!("Usage:");
    println!("  aethyme deploy plan [--repo <path>] [--diff|--json]");
    println!("  aethyme deploy execute [--repo <path>] --confirm <plan-sha256> [--json]");
    println!(
        "  aethyme deploy [--repo <path>] [--force] [--generated-only] [--with-graph [--graph-repository <owner/name>]]"
    );
    println!("  aethyme deploy bridge [--repo <path>]");
    println!("  aethyme deploy --local-only [--repo <path>] [--force]");
    println!("  aethyme deploy verify [--repo <path>] [--local-only|--generated-only]");
}

fn run_generated_only(repo: &Path, action: Action, force: bool) -> u8 {
    let command = match action {
        Action::Deploy => "deploy",
        Action::Verify => "verify",
        Action::Bridge => {
            eprintln!("aethyme deploy: --generated-only is unavailable for bridge");
            return 2;
        }
    };
    let mut args = vec![
        command.to_string(),
        "--repo".to_string(),
        repo.display().to_string(),
    ];
    if force {
        args.push("--force".to_string());
    }
    aethyme_enhance::cli::run(&args)
}

fn install_bridge(repo: &Path) -> u8 {
    match aethyme_enhance::local::install_bridge(repo) {
        Ok(actions) => {
            for action in actions {
                println!("{:<9} {}", action.action, action.path);
            }
            println!(
                "Review and commit AGENTS.md and CLAUDE.md; without local activation the bridge performs only one file-existence check."
            );
            0
        }
        Err(error) => {
            eprintln!("aethyme deploy bridge: {error}");
            1
        }
    }
}

fn deploy_local_repository(repo: &Path, force: bool) -> u8 {
    if !aethyme_enhance::local::bridge_installed(repo) {
        eprintln!(
            "aethyme deploy: local-only activation requires the committed inert bridge; run `aethyme deploy bridge --repo .`, review it, and commit it first"
        );
        return 1;
    }
    if let Err(error) = aethyme_enhance::local::prepare(repo) {
        eprintln!("aethyme deploy: {error}");
        return 1;
    }
    let scaffold = match aethyme_broker::init::scaffold_local(repo) {
        Ok(report) => report,
        Err(error) => {
            eprintln!("aethyme deploy: local broker scaffold: {error}");
            return 1;
        }
    };
    print_checks(&scaffold);
    let gates = match aethyme_broker::init::draft_gates(repo) {
        Ok(report) => report,
        Err(error) => {
            eprintln!("aethyme deploy: local gate draft: {error}");
            return 1;
        }
    };
    print_checks(&gates);
    match aethyme_enhance::local::deploy(repo, force) {
        Ok(actions) => {
            for action in actions {
                println!("{:<9} {}", action.action, action.path);
            }
        }
        Err(error) => {
            eprintln!("aethyme deploy: {error}");
            return 1;
        }
    }
    if let Err(error) = crate::repository_upgrade::write_current_marker(
        repo,
        crate::repository_upgrade::RepositoryMode::LocalOnly,
    ) {
        eprintln!("aethyme deploy: write local repository schema marker: {error}");
        return 1;
    }
    let verified = verify_local_repository(repo);
    if verified == 0 {
        println!("Local-only Aethyme activation verified; Git tracks no activation artifacts.");
        println!("Other clones remain inactive unless they create .aethyme/local/enabled.");
        print_readiness_followup();
    }
    verified
}

fn verify_local_repository(repo: &Path) -> u8 {
    if let Err(error) = crate::repository_upgrade::verify_current_marker(
        repo,
        crate::repository_upgrade::RepositoryMode::LocalOnly,
    ) {
        eprintln!("aethyme deploy verify: {error}");
        return 1;
    }
    match aethyme_enhance::local::verify(repo) {
        Ok(problems) if problems.is_empty() => {}
        Ok(problems) => {
            for problem in problems {
                eprintln!("fail      {problem}");
            }
            return 1;
        }
        Err(error) => {
            eprintln!("aethyme deploy verify: {error}");
            return 1;
        }
    }
    warn_broken_mcp_configs(repo);
    in_repo(repo, || {
        aethyme_broker::cli::run_resolved(&["certify".to_string()])
    })
}

fn print_checks(report: &aethyme_broker::init::InitReport) {
    for check in &report.checks {
        println!(
            "{:<9} {:<32} {}",
            format!("{:?}", check.status).to_lowercase(),
            check.id,
            check.detail
        );
    }
}

fn print_readiness_followup() {
    println!(
        "For the full operational readiness report, run `aethyme broker status readiness` from the deployed repository."
    );
}

fn print_artifact_ownership() {
    println!();
    println!("Repository deployment verified.");
    println!("Review and commit repository policy:");
    for path in [
        ".gitignore",
        ".aethyme/config.toml",
        ".aethyme/repository.json",
        ".aethyme/gates.toml (when generated)",
        ".aethyme/overrides/ (when present)",
        ".aethyme/generated/onboarding.json",
        ".aethyme/generated/act-starter.json",
        "AGENTS.md and CLAUDE.md",
        ".codex/skills/",
    ] {
        println!("  {path}");
    }
    println!("Optional local Claude integration:");
    println!("  .claude/skills/ and .claude/hooks/aethyme-load-context.sh");
    println!("  .claude/settings.local.json (machine-local; never commit)");
    println!("Ignored machine-local runtime state:");
    for path in aethyme_broker::broker_runtime_ignore_patterns() {
        println!("  {path}");
    }
    println!(
        "Next: review the generated policy, commit it, and retain `aethyme deploy verify --repo .` in CI."
    );
}

fn graph_repository(repo: &Path, explicit: Option<&str>) -> Result<String, String> {
    if let Some(repository) = explicit {
        return validate_graph_repository(repository);
    }
    let git = aethyme_broker::GitRepo::discover(repo).map_err(|error| error.to_string())?;
    let target = git.resolve_remote_target("origin", None).map_err(|error| {
        format!(
            "cannot derive graph repository identity from origin: {error}; pass --graph-repository <owner/name>"
        )
    })?;
    validate_graph_repository(&target.display_slug)
}

fn validate_graph_repository(value: &str) -> Result<String, String> {
    let value = value.trim().trim_end_matches(".git");
    let valid = value.split('/').count() >= 2
        && !value.starts_with('/')
        && !value.ends_with('/')
        && !value.contains(':')
        && !value.chars().any(char::is_whitespace);
    if !valid {
        return Err(format!(
            "invalid graph repository {value:?}; expected a credential-free owner/name slug"
        ));
    }
    Ok(value.to_string())
}

fn enroll_graph(repo: &Path, repository: &str) -> Result<(), String> {
    use toml_edit::{DocumentMut, Item, Table, value};

    use aethyme_broker::config_source;
    let config_path =
        config_source::config_path_or_default(&repo.join(config_source::CONFIG_DIR), "config")
            .map_err(|error| error.to_string())?;
    if config_source::ConfigFormat::from_path(&config_path)
        == Some(config_source::ConfigFormat::Yaml)
    {
        // Comment-preserving YAML edits are not reliable, so YAML is never
        // rewritten (#1223): print the exact patch and refuse.
        return Err(format!(
            "manual_yaml_edit_required: {} is YAML, which aethyme does not rewrite. \
             Add this, commit it, and rerun:\n\ngraph:\n  authority: committed_fragments\n  \
             repository: {repository}\n",
            config_path.display()
        ));
    }
    let text = std::fs::read_to_string(&config_path)
        .map_err(|error| format!("read {}: {error}", config_path.display()))?;
    let mut document = text
        .parse::<DocumentMut>()
        .map_err(|error| format!("parse {}: {error}", config_path.display()))?;
    if document.get("graph").is_none() {
        document["graph"] = Item::Table(Table::new());
    }
    let graph = document["graph"]
        .as_table_mut()
        .ok_or("[graph] in .aethyme/config.toml must be a TOML table")?;
    graph["authority"] = value("committed_fragments");
    graph["repository"] = value(repository);
    std::fs::write(&config_path, document.to_string())
        .map_err(|error| format!("write {}: {error}", config_path.display()))?;

    let version_path = repo.join(".aethyme/engine-version");
    std::fs::write(&version_path, format!("{}\n", env!("CARGO_PKG_VERSION")))
        .map_err(|error| format!("write {}: {error}", version_path.display()))?;
    println!("enabled   graph authority for {repository}");
    println!("deferred  graph generation until enrollment is reviewed and committed");
    println!(
        "Next graph step: commit the deployment, then run `aethyme graph refresh plan --repo . --diff`."
    );
    Ok(())
}
