//! What a deploy or verify prints.

use super::*;

pub(super) fn verify_repository(repo: &Path) -> u8 {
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

pub(super) fn print_checks(report: &aethyme_broker::init::InitReport) {
    for check in &report.checks {
        println!(
            "{:<9} {:<32} {}",
            format!("{:?}", check.status).to_lowercase(),
            check.id,
            check.detail
        );
    }
}

pub(super) fn print_readiness_followup() {
    println!(
        "For the full operational readiness report, run `aethyme broker status readiness` from the deployed repository."
    );
}

pub(super) fn print_artifact_ownership() {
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
