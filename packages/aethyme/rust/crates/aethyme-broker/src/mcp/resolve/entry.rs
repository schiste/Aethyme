use super::*;

/// Resolve `input.argv`. Never fails: an unresolvable chain comes back with
/// `resolved: false`, a reason, and the declared argv.
pub fn resolve(input: &ResolveInput<'_>) -> Resolution {
    let declared = input.argv.to_vec();
    // `env cmd ...` runs `cmd`: resolve that. Assignments and options are
    // not interpreted.
    if program_name(&input.argv[0]) == "env" && input.argv.len() > 1 {
        let next = &input.argv[1];
        if next.starts_with('-') || next.contains('=') {
            return unresolved(
                declared,
                None,
                failure(
                    "unsupported_launcher_form",
                    "`env` with options or NAME=VALUE assignments is not resolved; move the \
                     variables to env_file",
                ),
            );
        }
        let mut inner = resolve(&ResolveInput {
            argv: &input.argv[1..],
            cwd: input.cwd,
            path_env: input.path_env,
            npm_cache: input.npm_cache,
            allow_cached: input.allow_cached,
        });
        if !inner.resolved {
            inner.argv = declared.clone();
        }
        inner.declared = declared;
        return inner;
    }
    let launch = match parse_launcher(input.argv) {
        Ok(launch) => launch,
        Err(failure) => return unresolved(declared, None, failure),
    };
    let (launcher, outcome) = match launch {
        Launch::Direct => (None, resolve_direct(input)),
        Launch::Bin {
            launcher,
            bin,
            rest,
        } => (Some(launcher), resolve_bin(input, &bin, &rest)),
        Launch::Package {
            launcher,
            spec,
            rest,
        } => (Some(launcher), resolve_package(input, &spec, &rest)),
    };
    match outcome {
        Ok(found) => Resolution {
            declared,
            argv: found.finalized.argv,
            launcher,
            method: found.method,
            resolved: true,
            reason: None,
            message: None,
            package: found.package,
            notes: found.finalized.notes,
            identity: Some(found.finalized.identity),
            node_path: found.finalized.node_path,
        },
        Err(failure) => unresolved(declared, launcher, failure),
    }
}

pub(super) fn unresolved(
    declared: Vec<String>,
    launcher: Option<&'static str>,
    failure: Failure,
) -> Resolution {
    Resolution {
        argv: declared.clone(),
        declared,
        launcher,
        method: Method::Unresolved,
        resolved: false,
        reason: Some(failure.reason),
        message: Some(failure.message),
        package: None,
        notes: Vec::new(),
        identity: None,
        node_path: None,
    }
}
