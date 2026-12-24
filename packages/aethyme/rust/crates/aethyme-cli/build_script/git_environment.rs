//! A Git environment that reads only the source checkout.

use super::*;

fn clear_git_environment(command: &mut Command) {
    // Git environment variables can redirect repository discovery, refs, or
    // configuration. Remove every GIT_* override while preserving PATH and
    // the rest of Cargo's normal build environment.
    let inherited_git_variables = std::env::vars_os()
        .filter_map(|(name, _)| {
            name.to_string_lossy()
                .to_ascii_uppercase()
                .starts_with("GIT_")
                .then_some(name)
        })
        .collect::<Vec<_>>();
    for name in inherited_git_variables {
        command.env_remove(name);
    }
}

pub(super) fn null_device() -> &'static str {
    if cfg!(windows) { "NUL" } else { "/dev/null" }
}

pub(super) fn source_git_environment(command: &mut Command) {
    clear_git_environment(command);
    command
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", null_device())
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_NO_LAZY_FETCH", "1");
}
