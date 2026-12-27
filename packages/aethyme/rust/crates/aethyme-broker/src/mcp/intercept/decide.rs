use super::*;

pub(super) struct ShimCall {
    pub(super) name: String,
    pub(super) argv0: OsString,
    pub(super) rest: Vec<OsString>,
    pub(super) compiled: Option<Result<MatchFile, &'static str>>,
    pub(super) host: Option<PathBuf>,
    pub(super) path_env: Option<OsString>,
    pub(super) self_exe: Option<PathBuf>,
    pub(super) guard: bool,
    pub(super) depth: u32,
    pub(super) hops: u32,
    pub(super) interactive: bool,
    pub(super) started: Instant,
}

/// What a shim decided, without doing it (tests drive [`decide`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Exec the real tool; with a one-line note on stderr first when a
    /// managed call was deliberately not routed.
    PassThrough { real: PathBuf, note: Option<String> },
    /// No real tool: exit 127.
    NotFound,
    /// Hand off to `connect`: the last `caller_args` arguments are the
    /// caller's, and `caller_package` replaces the entry's package spec.
    HandOff {
        entry: String,
        fallback: Option<PathBuf>,
        caller_args: usize,
        caller_package: Option<String>,
    },
}

/// What a shim sees of its call.
pub struct ShimInput<'a> {
    pub name: &'a str,
    pub args: &'a [OsString],
    pub file: Option<&'a MatchFile>,
    pub guard: bool,
    /// Standard input is a terminal: a person, not an agent host.
    pub interactive: bool,
    pub path_env: Option<&'a OsStr>,
    pub self_exe: Option<&'a Path>,
}

/// Decide for one call.
pub fn decide(input: &ShimInput<'_>) -> Decision {
    let shim_dir = input.file.and_then(|file| file.shim_dir.as_deref());
    let real = find_real_tool(input.name, input.path_env, input.self_exe, shim_dir);
    let pass = |note: Option<String>| match &real {
        Some(path) => Decision::PassThrough {
            real: path.clone(),
            note,
        },
        None => Decision::NotFound,
    };
    if input.guard || input.interactive || input.self_exe.is_none() {
        return pass(None);
    }
    let Some(file) = input.file else {
        return pass(None);
    };
    let Some(argv) = utf8_argv(input.name, input.args) else {
        return pass(None);
    };
    let Some(found) = file.set.managed_match(&argv) else {
        return pass(None);
    };
    match file.set.route(&found) {
        Route::Connect {
            caller_args,
            caller_package,
        } if argv[1..].ends_with(&caller_args) => Decision::HandOff {
            entry: found.name,
            fallback: real.clone(),
            caller_args: caller_args.len(),
            caller_package,
        },
        Route::Connect { .. } => pass(Some(format!(
            "aethyme mcp: {}: not started through connect (arguments_not_suffix: the caller's \
             arguments are not the end of its command)",
            found.name
        ))),
        Route::Decline("interactive_arguments") => pass(None),
        Route::Decline(reason) => pass(Some(format!(
            "aethyme mcp: {}: not started through connect ({reason}; see the managed entry's \
             `args` and version)",
            found.name
        ))),
    }
}

pub(super) fn utf8_argv(name: &str, args: &[OsString]) -> Option<Vec<String>> {
    let mut argv = vec![name.to_string()];
    for arg in args {
        argv.push(arg.to_str()?.to_string());
    }
    Some(argv)
}
