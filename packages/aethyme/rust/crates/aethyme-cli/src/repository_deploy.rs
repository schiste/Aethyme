//! Canonical repository enrollment: broker scaffold plus embedded agent policy.

use std::path::{Path, PathBuf};

mod arguments;
mod generated_only;
mod graph;
mod local_only;
mod report;
mod warnings;
use arguments::{in_repo, parse_args, print_usage};
use generated_only::{install_bridge, run_generated_only};
use graph::{enroll_graph, graph_repository};
use local_only::{deploy_local_repository, verify_local_repository};
use report::{print_artifact_ownership, print_checks, print_readiness_followup, verify_repository};
use warnings::{
    warn_broken_hooks_path, warn_broken_mcp_configs, warn_primary_checkout_left_modified,
};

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
