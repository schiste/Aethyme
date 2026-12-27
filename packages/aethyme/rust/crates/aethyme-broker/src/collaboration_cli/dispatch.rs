//! Sending a command to its handler.

use super::*;

pub(super) type Output = (Value, String);

pub(super) fn dispatch(options: Options) -> Result<Output, Failure> {
    let main_root = main_root(options.repo.as_deref())?;
    let words: Vec<&str> = options.rest.iter().map(String::as_str).collect();
    // Everything but `status` and `enroll` needs an enabled policy; refuse
    // before reading any argument file or touching state.
    let project_command = matches!(
        words.as_slice(),
        ["project", "enroll", ..] | ["project", "bind", ..]
    );
    if !matches!(words.first(), Some(&"status" | &"enroll") | None) && !project_command {
        require_enabled(&main_root)?;
    }
    match words.as_slice() {
        ["status"] => status(&main_root),
        ["enroll", rest @ ..] => enroll(
            &main_root,
            &current_worktree(options.repo.as_deref())?,
            rest,
        ),
        ["project", rest @ ..] => project::command(
            &main_root,
            &current_worktree(options.repo.as_deref())?,
            rest,
        ),
        ["contribution", "revise", rest @ ..] => contribution::revise(&main_root, rest),
        ["capture", "recover"] => capture_recover(&main_root),
        ["capture", "abort", rest @ ..] => capture_abort(&main_root, rest),
        ["capture", "receipt", rest @ ..] => capture_receipt(&main_root, rest),
        ["capture", "release", rest @ ..] => lifecycle::capture_release(&main_root, rest),
        ["gc", "plan"] => gc_plan_command(&main_root),
        ["gc", "apply", rest @ ..] => gc_apply_command(&main_root, rest),
        ["gc", "resume"] => gc_resume_command(&main_root),
        ["context", rest @ ..] => context(&main_root, rest),
        ["brief", "attach", rest @ ..] => brief_attach(&main_root, rest),
        [
            "sensitive",
            verb @ ("quarantine" | "purge" | "resume" | "status"),
            rest @ ..,
        ] => sensitive::command(&main_root, verb, rest),
        ["resolution", "prepare", rest @ ..] => resolution::prepare(&main_root, rest),
        ["resolution", "status", rest @ ..] => resolution::status(&main_root, rest),
        ["resolution", "mark-dispatching", rest @ ..] => {
            resolution::mark_dispatching(&main_root, rest)
        }
        ["resolution", "mark-unknown", rest @ ..] => resolution::mark_unknown(&main_root, rest),
        ["resolution", "packet", rest @ ..] => resolution::packet(&main_root, rest),
        ["resolution", "input", rest @ ..] => resolution::input(&main_root, rest),
        ["resolution", "import", rest @ ..] => resolution::import(&main_root, rest),
        ["resolution", "attach", rest @ ..] => resolution::attach(&main_root, rest),
        ["authority", "status", rest @ ..] => lifecycle::authority_status(&main_root, rest),
        ["target", "status", rest @ ..] => lifecycle::target_status(&main_root, rest),
        ["target", "budget", "project", rest @ ..] => {
            lifecycle::budget_project_configure(&main_root, rest)
        }
        ["target", "budget", "objective", rest @ ..] => {
            lifecycle::budget_objective_authorize(&main_root, rest)
        }
        ["target", "budget", "status", rest @ ..] => lifecycle::budget_status(&main_root, rest),
        ["target", "verifier", "policy-id", rest @ ..] => {
            lifecycle::verifier_policy_id(&main_root, rest)
        }
        ["target", "verifier", "prepare", rest @ ..] => {
            lifecycle::verifier_prepare(&main_root, rest)
        }
        ["target", "verifier", "configure", rest @ ..] => {
            lifecycle::verifier_configure(&main_root, rest)
        }
        ["target", "verifier", "status", rest @ ..] => lifecycle::verifier_status(&main_root, rest),
        ["target", "verifier", "revoke", rest @ ..] => lifecycle::verifier_revoke(&main_root, rest),
        [
            "target",
            "capture-notice",
            verb @ ("ingest" | "list"),
            rest @ ..,
        ] => lifecycle::capture_notice(&main_root, verb, rest),
        ["target", "run", "status", rest @ ..] => lifecycle::service_status(&main_root, rest),
        ["target", "native-gates", rest @ ..] => lifecycle::native_gate_retention(&main_root, rest),
        [
            "target",
            verb @ ("propose" | "select" | "hold" | "resume"),
            rest @ ..,
        ] => lifecycle::target_change(&main_root, verb, rest),
        ["stop", rest @ ..] => lifecycle::stop(&main_root, rest),
        ["export", rest @ ..] => lifecycle::export(&main_root, rest),
        ["handoff", "show", rest @ ..] => lifecycle::handoff_show(&main_root, rest),
        ["sync", "status", rest @ ..] => lifecycle::sync_status(&main_root, rest),
        ["target", "run", rest @ ..] if rest.contains(&"--appointment") => {
            lifecycle::target_run(&main_root, rest)
        }
        ["target", "run", ..] | ["sync", ..] | ["handoff", "dispatch", ..] => {
            Err(lifecycle::unsupported())
        }

        _ => Err(Failure::usage(format!(
            "unknown collab command `{}`",
            options.rest.join(" ")
        ))),
    }
}

fn main_root(repo: Option<&Path>) -> Result<PathBuf, Failure> {
    let start = match repo {
        Some(path) => path.to_path_buf(),
        None => std::env::current_dir().map_err(|error| {
            Failure::domain("io", format!("cannot read the current directory: {error}"))
        })?,
    };
    crate::git::GitRepo::discover(&start)
        .and_then(|repo| repo.main_root())
        .map_err(|error| {
            Failure::refused(
                "not_a_repository",
                format!("{}: {error}", start.display()),
                "run it inside a Git repository, or pass --repo <path>",
            )
        })
}
