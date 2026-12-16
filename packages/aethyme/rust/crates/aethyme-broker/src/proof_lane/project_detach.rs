//! `proof project <lane> start|resume --detach`: start the session in its
//! own process group with null stdin and a log under `.aethyme/logs/`, and
//! never wait for it. Honors the same background suppression as `proof run`.

use std::path::Path;

use super::detach::{BACKGROUND_ENV, program};
use super::lane::ProjectLane;
use super::project_report::ProjectAction;

pub fn spawn(
    main_root: &Path,
    (lane, name): (ProjectLane, &str),
    action: ProjectAction,
    head: Option<&str>,
) -> Result<String, String> {
    if !crate::background_config::enabled(BACKGROUND_ENV)
        || crate::gc::background_process_is_suppressed()
    {
        return Err("background work is suppressed in this environment".into());
    }
    let program = program().ok_or("cannot locate the aethyme executable")?;
    let logs = main_root.join(".aethyme/logs");
    let log_name = format!("proof-project-{}-{name}.log", lane.as_str());
    let log = std::fs::create_dir_all(&logs)
        .and_then(|()| std::fs::File::create(logs.join(&log_name)))
        .and_then(|file| Ok((file.try_clone()?, file)))
        .map_err(|error| format!("cannot write {log_name}: {error}"))?;
    let mut command = std::process::Command::new(program);
    command
        .args(["broker", "advanced", "proof", "project"])
        .args([lane.as_str(), action.as_str(), name]);
    if let Some(head) = head {
        command.args(["--head", head]);
    }
    command
        .arg("--json")
        .current_dir(main_root)
        .stdin(std::process::Stdio::null())
        .stdout(log.0)
        .stderr(log.1);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }
    command
        .spawn()
        .map(|_| format!(".aethyme/logs/{log_name}"))
        .map_err(|error| format!("cannot start the project session: {error}"))
}
