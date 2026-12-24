//! `--local-only` deploy and verify.

use super::*;

pub(super) fn deploy_local_repository(repo: &Path, force: bool) -> u8 {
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

pub(super) fn verify_local_repository(repo: &Path) -> u8 {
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
