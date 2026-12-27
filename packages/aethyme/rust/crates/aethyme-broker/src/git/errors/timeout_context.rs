//! Which command and directory a timeout belongs to.

use super::*;

/// The first argument that is not an option or an option's value
/// (`-c key=value`, `-C path`), which is the Git subcommand.
pub(in super::super) fn git_subcommand(args: &str) -> String {
    let mut words = args.split_whitespace();
    while let Some(word) = words.next() {
        if matches!(
            word,
            "-c" | "-C" | "--git-dir" | "--work-tree" | "--namespace"
        ) {
            words.next();
        } else if !word.starts_with('-') {
            return word.to_owned();
        }
    }
    String::new()
}

/// A directory for a message: its last two components, or `~` for a home
/// directory. Never an absolute path.
pub(in super::super) fn git_timeout_directory(directory: &Path) -> String {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    if home.is_some_and(|home| Path::new(&home) == directory) {
        return "~".to_owned();
    }
    let names = directory
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>();
    match names.as_slice() {
        [] => ".".to_owned(),
        [only] => only.clone(),
        [.., parent, leaf] => format!("{parent}/{leaf}"),
    }
}

/// Whether the enclosing deadline, not a per-call limit of `per_call` from
/// `started`, is what bounds a command.
pub(in super::super) fn outer_deadline_bounds(started: Instant, per_call: Duration) -> bool {
    active_git_deadline().is_some_and(|outer| {
        started
            .checked_add(per_call)
            .is_none_or(|requested| outer <= requested)
    })
}

/// Whether `deadline` is the enclosing deadline itself.
pub(in super::super) fn deadline_is_outer(deadline: Instant) -> bool {
    active_git_deadline().is_some_and(|outer| outer <= deadline)
}
