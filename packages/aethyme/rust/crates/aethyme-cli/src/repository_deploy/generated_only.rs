//! Generated guidance and the bridge, without enrollment.

use super::*;

pub(super) fn run_generated_only(repo: &Path, action: Action, force: bool) -> u8 {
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

pub(super) fn install_bridge(repo: &Path) -> u8 {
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
